#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod archive;
mod install;
mod os;
#[path = "../../src/webview_runtime.rs"]
mod webview_runtime;

use archive::Package;
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{Emitter, Manager};
use windows::{
    Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
    core::HSTRING,
};

#[cfg(feature = "player")]
const APP: &str = "RTX Video Player";
#[cfg(not(feature = "player"))]
const APP: &str = "RTX Screen Enhancer";
const UNINSTALL: &str = "Uninstall.exe";
type R<T> = Result<T, String>;
trait ErrorText<T> {
    fn msg(self) -> R<T>;
}
impl<T, E: std::fmt::Display> ErrorText<T> for Result<T, E> {
    fn msg(self) -> R<T> {
        self.map_err(|e| e.to_string())
    }
}

struct Setup {
    pkg: Package,
    exe: PathBuf,
    initial: PathBuf,
    busy: AtomicBool,
    cancel: AtomicBool,
    finished: Mutex<Option<PathBuf>>,
}
type Session = Arc<Setup>;
#[tauri::command]
fn details(state: tauri::State<'_, Session>) -> Value {
    json!({"app":APP,"player":cfg!(feature="player"),"version":state.pkg.version,
        "remove":state.pkg.remove,"path":state.initial,"size":state.pkg.size(),
        "existing":state.initial.join(UNINSTALL).is_file()})
}
#[tauri::command]
async fn choose(window: tauri::WebviewWindow) -> R<Option<PathBuf>> {
    let owner = window.hwnd().msg()?.0 as isize;
    tauri::async_runtime::spawn_blocking(move || os::choose(owner))
        .await
        .msg()?
}
#[tauri::command]
fn cancel(state: tauri::State<'_, Session>) {
    if !state.pkg.remove {
        state.cancel.store(true, Ordering::Release);
    }
}
#[tauri::command]
fn launch(state: tauri::State<'_, Session>) -> R<()> {
    if state.pkg.remove {
        return Err("Приложение удалено".into());
    }
    let path = state
        .finished
        .lock()
        .msg()?
        .clone()
        .ok_or("Сначала завершите установку")?;
    Command::new(path.join(format!("{APP}.exe")))
        .current_dir(&path)
        .env_remove("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER")
        .env_remove("WEBVIEW2_USER_DATA_FOLDER")
        .spawn()
        .msg()?;
    Ok(())
}
#[tauri::command]
async fn begin(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Session>,
    path: String,
    desktop: bool,
) -> R<Vec<String>> {
    let s = state.inner().clone();
    if s.finished.lock().msg()?.is_some() || s.busy.swap(true, Ordering::AcqRel) {
        return Err("Уже запущено".into());
    }
    s.cancel.store(false, Ordering::Release);
    let result = tauri::async_runtime::spawn_blocking(move || {
        let root = if s.pkg.remove {
            s.initial.clone()
        } else {
            PathBuf::from(path.trim())
        };
        let notify = |count: u64, item: &str| {
            let key = if item.starts_with("Dependencies/NVIDIA-VideoFX/") {
                "rtx"
            } else if item.starts_with("Dependencies/WebView2/") {
                "web"
            } else if item.starts_with("Dependencies/DLSS-NR/") {
                "nr"
            } else if item.starts_with("Dependencies/FFmpeg/") {
                "video"
            } else if item.starts_with("Player/") {
                "player"
            } else if item == "Commit" {
                "commit"
            } else if item == "Done" {
                "done"
            } else {
                "app"
            };
            let _ = window.emit("setup-progress", json!({"count":count,"component":key}));
        };
        let warnings = if s.pkg.remove {
            install::remove(&s.pkg, &root, true, notify)
        } else {
            install::install(&s.pkg, &s.exe, &root, desktop, true, &s.cancel, notify)
        }?;
        *s.finished.lock().msg()? = Some(root);
        Ok(warnings)
    })
    .await
    .msg();
    state.busy.store(false, Ordering::Release);
    result?
}

fn run_test(pkg: &Package, exe: &Path, parent: &Path) -> R<()> {
    if pkg.remove || !parent.is_dir() {
        return Err("Test requires an existing scratch directory".into());
    }
    let tmp = install::Temp::new(parent)?;
    let root = tmp.0.join(format!("Тест программы {APP}"));
    let stop = AtomicBool::new(false);
    let idle = |_: u64, _: &str| {};
    let log = parent.join(format!("test-{APP}.txt"));
    fs::write(&log, "Installing\n").msg()?;
    install::install(pkg, exe, &root, false, false, &stop, idle)?;
    let items = pkg.files.len();
    for entry in &pkg.files {
        if !archive::matches_file(&root.join(&entry.name), entry) {
            return Err(format!("Bad file {}", entry.name));
        }
    }
    let marker = root.join("settings/keep.txt");
    fs::create_dir_all(marker.parent().unwrap()).msg()?;
    fs::write(&marker, "retained").msg()?;
    fs::write(&log, format!("{items} hashes verified. Checking upgrade\n")).msg()?;
    install::install(pkg, exe, &root, false, false, &stop, idle)?;
    let tool = Package::load(&root.join(UNINSTALL))?;
    fs::write(&log, "Checking uninstall\n").msg()?;
    fs::write(root.join("README.txt"), "user change").msg()?;
    install::remove(&tool, &root, false, idle)?;
    if root.join(format!("{APP}.exe")).exists()
        || root.join(UNINSTALL).exists()
        || root.join("Dependencies").exists()
        || fs::read_to_string(marker).msg()? != "retained"
        || fs::read_to_string(root.join("README.txt")).msg()? != "user change"
    {
        return Err("Uninstall verification failed".into());
    }
    stop.store(true, Ordering::Release);
    let aborted = tmp.0.join("Отмена");
    let result = install::install(pkg, exe, &aborted, false, false, &stop, idle);
    if result.err().as_deref() != Some(install::CANCELLED) || aborted.exists() {
        return Err("Cancel verification failed".into());
    }
    fs::write(&log,format!("OK {APP} {}. {items} file hashes, new install, upgrade, preserved settings and edited files, uninstall, cancel.\n",pkg.version)).msg()
}

fn start() -> R<()> {
    let exe = env::current_exe().msg()?;
    let pkg = Package::load(&exe)?;
    let args: Vec<_> = env::args_os().collect();
    if args.get(1).is_some_and(|s| s == "--test-package") {
        let dir = PathBuf::from(args.get(2).ok_or("No test folder")?);
        return run_test(&pkg, &exe, &dir);
    }
    if args.get(1).is_some_and(|s| s == "--verify-package") {
        return pkg.extract(&exe, None, false, |_, _| Ok(()));
    }
    let initial = if pkg.remove {
        if !args.get(1).is_some_and(|s| s == "--remove-installed") {
            if !exe
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case(UNINSTALL))
            {
                return Err("Запустите Uninstall.exe в папке приложения.".into());
            }
            // Copy only the small uninstall stub so the original directory can be released.
            let tmp = env::temp_dir().join(format!("{}-{}-remove.exe", APP, std::process::id()));
            let mut dest = fs::File::create_new(&tmp).msg()?;
            std::io::copy(&mut fs::File::open(&exe).msg()?, &mut dest).msg()?;
            drop(dest);
            Command::new(tmp)
                .arg("--remove-installed")
                .arg(exe.parent().ok_or("Папка")?)
                .current_dir(env::temp_dir())
                .spawn()
                .msg()?;
            return Ok(());
        }
        let root = PathBuf::from(args.get(2).ok_or("Нет папки удаления")?);
        let other = install::prior(&root)?.ok_or("Папка установки не найдена")?;
        if serde_json::to_vec(&other).msg()? != serde_json::to_vec(&pkg).msg()? {
            return Err("Неверная папка установки".into());
        }
        root
    } else {
        os::default_dir()?
    };
    let mut browser = None;
    let fixed_key = "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER";
    if env::var_os(fixed_key).is_some_and(|s| !Path::new(&s).join("msedgewebview2.exe").is_file()) {
        unsafe { env::remove_var(fixed_key) }
    }
    if tauri::webview_version().is_err() || env::var_os("RTX_SETUP_TEST_FIXED").is_some() {
        let scratch = install::Temp::new(&env::temp_dir())?;
        if pkg.remove {
            for e in pkg
                .files
                .iter()
                .filter(|f| f.name.starts_with("Dependencies/WebView2/"))
            {
                let origin = initial.join(&e.name);
                let dest = scratch.0.join(&e.name);
                if !archive::matches_file(&origin, e) {
                    return Err("Среда WebView2 повреждена.".into());
                }
                fs::create_dir_all(dest.parent().unwrap()).msg()?;
                fs::copy(origin, dest).msg()?;
            }
        } else {
            pkg.extract(&exe, Some(&scratch.0), true, |_, _| Ok(()))?;
        }
        let fixed = scratch.0.join("Dependencies/WebView2");
        webview_runtime::prepare_fixed(&fixed);
        unsafe { env::set_var(fixed_key, fixed) }
        browser = Some(scratch);
    }
    let s = Arc::new(Setup {
        pkg,
        exe,
        initial,
        busy: AtomicBool::new(false),
        cancel: AtomicBool::new(false),
        finished: Mutex::new(None),
    });
    let managed = s.clone();
    let ui = tauri::Builder::default()
        .manage(s)
        .on_window_event(move |_, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if managed.busy.load(Ordering::Acquire) {
                    api.prevent_close();
                }
            }
        })
        .setup(|app| {
            let w = app.get_webview_window("main").ok_or("setup window")?;
            let remove = app.state::<Session>().pkg.remove;
            w.set_title(&format!(
                "{} · {}",
                APP,
                if remove {
                    "Удаление"
                } else {
                    "Установка"
                }
            ))?;
            if let Some(monitor) = w.current_monitor()? {
                let size = monitor
                    .work_area()
                    .size
                    .to_logical::<f64>(monitor.scale_factor());
                if size.width < 1010.0 || size.height < 678.0 {
                    let _ = w.set_size(tauri::LogicalSize::new(
                        (size.width - 16.).clamp(670., 992.),
                        (size.height - 16.).clamp(490., 658.),
                    ));
                    let _ = w.center();
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            details, choose, begin, launch, cancel
        ])
        .build(tauri::generate_context!())
        .msg()?;
    ui.run_return(|_, _| {});
    drop(browser);
    Ok(())
}
fn main() {
    if let Err(e) = start() {
        if env::args_os()
            .nth(1)
            .is_some_and(|s| s == "--test-package" || s == "--verify-package")
        {
            eprintln!("{e}");
            std::process::exit(2);
        }
        unsafe {
            let _ = MessageBoxW(
                None,
                &HSTRING::from(e),
                &HSTRING::from(APP),
                MB_ICONERROR | MB_OK,
            );
        }
        std::process::exit(1)
    }
}
