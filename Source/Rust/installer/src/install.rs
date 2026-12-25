use crate::{
    APP, ErrorText, R, UNINSTALL,
    archive::{Package, matches_file},
    os,
};
use std::{
    collections::HashSet,
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const FOREIGN: &str = "В этой папке есть другие файлы. Выберите отдельную папку для приложения.";
const LOCKED: &str = "Закройте приложение, в том числе в трее, и повторите попытку.";
pub const CANCELLED: &str = "Установка отменена";
pub struct Temp(pub PathBuf);
impl Temp {
    pub fn new(parent: &Path) -> R<Self> {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .msg()?
            .as_nanos();
        let name = format!(".rtx-{}-{id}", std::process::id());
        let p = parent.join(name);
        fs::create_dir(&p).msg()?;
        Ok(Self(p))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        if self
            .0
            .file_name()
            .is_some_and(|x| x.to_string_lossy().starts_with(".rtx-"))
            && fs::symlink_metadata(&self.0).is_ok_and(|s| s.file_attributes() & 1024 == 0)
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
fn validate(root: &Path) -> R<()> {
    use std::path::{Component, Prefix};
    if !matches!(root.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
        || !root.is_absolute()
        || root.parent().is_none()
        || root
            .to_string_lossy()
            .contains(['*', '?', '<', '>', '|', '"'])
        || root
            .to_string_lossy()
            .split(['\\', '/'])
            .any(|s| s == "." || s == ".." || s.ends_with(['.', ' ']))
        || root
            .components()
            .skip(2)
            .any(|s| s.as_os_str().to_string_lossy().contains(':'))
    {
        return Err("Выберите папку на локальном диске.".into());
    }
    for p in root.ancestors() {
        if let Ok(m) = p.symlink_metadata() {
            if m.file_attributes() & 1024 != 0 || !m.is_dir() {
                return Err("Выберите обычную папку без ссылок и перенаправлений.".into());
            }
        }
    }
    Ok(())
}
fn checked(root: &Path, relative: &str) -> R<PathBuf> {
    let mut p = root.to_owned();
    for name in relative.split('/') {
        p.push(name);
        match p.symlink_metadata() {
            Ok(m) if m.file_attributes() & 1024 != 0 => return Err(FOREIGN.into()),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => (),
        }
    }
    Ok(p)
}
pub fn prior(root: &Path) -> R<Option<Package>> {
    validate(root)?;
    if !root.exists() || fs::read_dir(root).msg()?.next().is_none() {
        return Ok(None);
    }
    let u = checked(root, UNINSTALL)?;
    if u.is_file() {
        let pkg = Package::load(&u).map_err(|_| FOREIGN)?;
        if pkg.remove && pkg.app == APP {
            return Ok(Some(pkg));
        }
    }
    // An earlier uninstall may have left only application preferences.
    if fs::read_dir(root).msg()?.all(|item| {
        item.is_ok_and(|v| {
            matches!(
                v.file_name().to_str(),
                Some("settings" | "export-folders.json" | "logs" | "export-paused.json")
            )
        })
    }) {
        return Ok(None);
    }
    Err(FOREIGN.into())
}
fn move_file(old: &Path, new: &Path) -> R<()> {
    if new.try_exists().msg()? {
        return Err(FOREIGN.into());
    }
    fs::create_dir_all(new.parent().ok_or(FOREIGN)?).msg()?;
    fs::rename(old, new).map_err(|e| format!("{LOCKED} ({e})"))
}
// Every file replacement is journalled in memory until the whole set is in place.
// Never replace a file that was not part of this product's previous manifest.
fn commit(root: &Path, old_names: &[String], stage: Option<(&Path, &Package)>) -> R<()> {
    let backup = Temp::new(root.parent().ok_or(FOREIGN)?)?;
    let mut undo = Vec::<(PathBuf, PathBuf)>::new();
    let mut swap = |from: PathBuf, to: PathBuf| -> R<()> {
        move_file(&from, &to)?;
        undo.push((to, from));
        Ok(())
    };
    let result = (|| {
        for name in old_names {
            let from = checked(root, name)?;
            if from.try_exists().msg()? {
                swap(from, backup.0.join(name))?
            }
        }
        if let Some((folder, pkg)) = stage {
            for name in pkg.files.iter().map(|e| e.name.as_str()).chain([UNINSTALL]) {
                let target = checked(root, name)?;
                swap(folder.join(name), target)?;
            }
        }
        Ok(())
    })();
    if let Err(e) = result {
        let mut restored = true;
        for (a, b) in undo.into_iter().rev() {
            if move_file(&a, &b).is_err() {
                restored = false;
            }
        }
        if !restored {
            let path = backup.0.display().to_string();
            std::mem::forget(backup);
            return Err(format!("Резервные файлы сохранены в {path}. {e}"));
        }
        return Err(e);
    }
    for name in old_names {
        let mut p = root.join(name);
        while p.pop() && p != root && p.starts_with(root) {
            if fs::remove_dir(&p).is_err() {
                break;
            }
        }
    }
    Ok(())
}
pub fn install(
    pkg: &Package,
    exe: &Path,
    root: &Path,
    desktop: bool,
    integration: bool,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, &str),
) -> R<Vec<String>> {
    let old = prior(root)?;
    let mut retired = Vec::new();
    if integration
        && os::current().is_some_and(|p| {
            !p.as_os_str().eq_ignore_ascii_case(root.as_os_str()) && p.join(UNINSTALL).is_file()
        })
    {
        return Err("Для обновления выберите прежнюю папку установки. Для переноса сначала удалите установленную версию.".into());
    }
    let needs = pkg.size() + 64 * 1024 * 1024;
    if os::available(root)? < needs {
        return Err(format!(
            "Недостаточно места. Нужно {:.2} ГБ.",
            needs as f64 / 1073741824.0
        ));
    }
    let mut known = HashSet::new();
    if let Some(previous) = &old {
        for e in &previous.files {
            let p = checked(root, &e.name)?;
            if p.is_file() {
                if !matches_file(&p, e) {
                    return Err(format!(
                        "Файл {} был изменён. Сохраните его отдельно перед обновлением.",
                        e.name
                    ));
                }
                retired.push(e.name.clone());
            }
            known.insert(e.name.to_lowercase());
            if cancel.load(Ordering::Relaxed) {
                return Err(CANCELLED.into());
            }
        }
        retired.push(UNINSTALL.to_owned());
    }
    for entry in &pkg.files {
        let p = checked(root, &entry.name)?;
        if p.exists() && !known.contains(&entry.name.to_lowercase()) {
            return Err(FOREIGN.into());
        }
    }
    let parent = root.parent().ok_or(FOREIGN)?;
    fs::create_dir_all(parent).msg()?;
    let staged = Temp::new(parent)?;
    let mut last = Instant::now();
    pkg.extract(exe, Some(&staged.0), false, |done, name| {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        if last.elapsed().as_millis() >= 75 {
            last = Instant::now();
            progress(done, name)
        }
        Ok(())
    })?;
    pkg.uninstaller(exe, &staged.0)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    progress(pkg.size() - 1, "Commit");
    fs::create_dir_all(root).msg()?;
    validate(root)?;
    commit(root, &retired, Some((&staged.0, pkg)))?;
    let warnings = if integration {
        os::register(root, desktop, pkg.size()).unwrap_or_else(|e| {
            vec![format!(
                "Программа установлена. Не удалось создать все ярлыки и запись Windows. {e}"
            )]
        })
    } else {
        Vec::new()
    };
    progress(pkg.size(), "Done");
    Ok(warnings)
}
pub fn remove(
    pkg: &Package,
    root: &Path,
    integration: bool,
    mut progress: impl FnMut(u64, &str),
) -> R<Vec<String>> {
    let previous = prior(root)?.ok_or(FOREIGN)?;
    if !pkg.remove || serde_json::to_vec(pkg).msg()? != serde_json::to_vec(&previous).msg()? {
        return Err(FOREIGN.into());
    }
    let mut retired = Vec::new();
    let mut done = 0;
    let mut changed = 0;
    for e in &pkg.files {
        let p = checked(root, &e.name)?;
        if p.is_file() {
            if matches_file(&p, e) {
                retired.push(e.name.clone());
            } else {
                changed += 1
            }
        }
        done += e.size;
        progress(done, &e.name);
    }
    retired.push(UNINSTALL.to_owned());
    commit(root, &retired, None)?;
    let mut warnings = vec![];
    if integration {
        if let Err(e) = os::unregister(root) {
            warnings.push(e)
        }
    }
    if changed != 0 {
        warnings.push(format!(
            "Изменённые файлы оставлены в папке приложения ({changed})."
        ))
    }
    let _ = fs::remove_dir(root);
    progress(pkg.size(), "Done");
    Ok(warnings)
}
#[test]
fn reject_bad_locations() {
    for p in [
        r"C:\",
        r"C:\test\..\other",
        r"\\server\test",
        r"foo",
        r"C:\test:stream",
    ] {
        assert!(validate(Path::new(p)).is_err());
    }
}
