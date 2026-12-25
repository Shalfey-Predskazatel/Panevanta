use crate::{APP, ErrorText, R, UNINSTALL};
use std::{
    ffi::OsString,
    fs,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::HWND, Storage::FileSystem::GetDiskFreeSpaceExW, System::Com::*, UI::Shell::*,
    },
    core::{GUID, HSTRING, Interface},
};
use winreg::{RegKey, enums::*};

fn with_com<T>(run: impl FnOnce() -> R<T>) -> R<T> {
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().msg()? };
    let v = run();
    unsafe { CoUninitialize() };
    v
}
fn path_string(p: &Path) -> HSTRING {
    HSTRING::from(p.as_os_str())
}
fn from_ptr(p: windows::core::PWSTR) -> PathBuf {
    let os = unsafe { OsString::from_wide(p.as_wide()) };
    unsafe { CoTaskMemFree(Some(p.as_ptr().cast())) };
    PathBuf::from(os)
}
fn folder(g: &GUID) -> R<PathBuf> {
    Ok(from_ptr(
        unsafe { SHGetKnownFolderPath(g, KF_FLAG_DEFAULT, None) }.msg()?,
    ))
}
pub fn choose(owner: isize) -> R<Option<PathBuf>> {
    with_com(|| unsafe {
        let picker: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).msg()?;
        picker
            .SetOptions(
                picker.GetOptions().msg()?
                    | FOS_FORCEFILESYSTEM
                    | FOS_NOCHANGEDIR
                    | FOS_PICKFOLDERS
                    | FOS_PATHMUSTEXIST,
            )
            .msg()?;
        if let Err(e) = picker.Show(Some(HWND(owner as _))) {
            if e.code().0 as u32 == 0x800704c7 {
                return Ok(None);
            }
            return Err(e.to_string());
        }
        let mut dir = from_ptr(
            picker
                .GetResult()
                .msg()?
                .GetDisplayName(SIGDN_FILESYSPATH)
                .msg()?,
        );
        if !dir.file_name().is_some_and(|s| s.eq_ignore_ascii_case(APP)) {
            dir.push(APP)
        }
        Ok(Some(dir))
    })
}
pub fn available(dir: &Path) -> R<u64> {
    let mut bytes = 0;
    let volume = dir
        .ancestors()
        .find(|p| p.is_dir())
        .ok_or("Диск недоступен")?;
    unsafe { GetDiskFreeSpaceExW(&path_string(volume), Some(&mut bytes), None, None) }.msg()?;
    Ok(bytes)
}
fn key() -> String {
    format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Shalfey.{APP}")
}
pub fn current() -> Option<PathBuf> {
    let k = RegKey::predef(HKEY_CURRENT_USER).open_subkey(key()).ok()?;
    let v: String = k.get_value("InstallLocation").ok()?;
    Some(PathBuf::from(v))
}
pub fn default_dir() -> R<PathBuf> {
    if let Some(p) = current().filter(|p| p.join(UNINSTALL).is_file()) {
        return Ok(p);
    }
    Ok(folder(&FOLDERID_LocalAppData)?.join("Programs").join(APP))
}
fn link(path: &Path, dir: &Path, remove: bool) -> R<bool> {
    let target = dir.join(format!("{APP}.exe"));
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).msg()?;
        let persist: IPersistFile = shell.cast().msg()?;
        let file = path_string(path);
        if path.exists() {
            if fs::symlink_metadata(path).msg()?.file_type().is_symlink() {
                return Ok(false);
            }
            persist.Load(&file, STGM_READ).msg()?;
            let mut buf = [0u16; 2048];
            shell.GetPath(&mut buf, std::ptr::null_mut(), 0).msg()?;
            let len = buf.iter().position(|&x| x == 0).unwrap_or(buf.len());
            let old = PathBuf::from(OsString::from_wide(&buf[..len]));
            if !old.as_os_str().eq_ignore_ascii_case(target.as_os_str()) {
                return Ok(false);
            }
            if remove {
                fs::remove_file(path).msg()?;
                return Ok(true);
            }
        }
        if !remove {
            let exe = path_string(&target);
            shell.SetPath(&exe).msg()?;
            shell.SetWorkingDirectory(&path_string(dir)).msg()?;
            shell.SetIconLocation(&exe, 0).msg()?;
            shell.SetDescription(&HSTRING::from(APP)).msg()?;
            persist.Save(&file, true).msg()?;
        }
    }
    Ok(true)
}
fn shortcuts(dir: &Path, desktop: bool, remove: bool) -> R<Vec<String>> {
    with_com(|| {
        let mut warnings = vec![];
        for (key, title) in [
            (FOLDERID_Programs, "Пуск"),
            (FOLDERID_Desktop, "Рабочий стол"),
        ] {
            if key == FOLDERID_Desktop && !desktop {
                continue;
            }
            let path = folder(&key)?.join(format!("{APP}.lnk"));
            if !matches!(link(&path, dir, remove), Ok(true)) && !remove {
                warnings.push(format!(
                    "В папке «{title}» уже есть другой ярлык или папка недоступна."
                ))
            }
        }
        Ok(warnings)
    })
}
pub fn register(dir: &Path, desktop: bool, total: u64) -> R<Vec<String>> {
    let (k, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(key())
        .msg()?;
    let exe = dir.join(format!("{APP}.exe"));
    let uninstall = format!("\"{}\"", dir.join(UNINSTALL).display());
    k.set_value("InstallLocation", &dir.as_os_str()).msg()?;
    k.set_value("DisplayName", &APP).msg()?;
    k.set_value("DisplayVersion", &env!("CARGO_PKG_VERSION"))
        .msg()?;
    k.set_value("Publisher", &"Shalfey-Predskazatel").msg()?;
    k.set_value("DisplayIcon", &exe.as_os_str()).msg()?;
    k.set_value("UninstallString", &uninstall).msg()?;
    k.set_value(
        "URLInfoAbout",
        &"https://github.com/Shalfey-Predskazatel/Panevanta",
    )
    .msg()?;
    k.set_value("EstimatedSize", &((total / 1024) as u32))
        .msg()?;
    k.set_value("NoModify", &1u32).msg()?;
    k.set_value("NoRepair", &1u32).msg()?;
    shortcuts(dir, desktop, false)
}
pub fn unregister(dir: &Path) -> R<()> {
    let _ = shortcuts(dir, true, true);
    if current().is_some_and(|d| d.as_os_str().eq_ignore_ascii_case(dir.as_os_str())) {
        RegKey::predef(HKEY_CURRENT_USER)
            .delete_subkey(key())
            .msg()?;
    }
    Ok(())
}
