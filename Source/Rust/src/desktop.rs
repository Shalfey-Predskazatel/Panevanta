//! Runtime resolution shared by the installed and the portable Windows builds.
use std::path::{Path,PathBuf};
#[path="webview_runtime.rs"]
mod runtime;

pub fn dependencies(program: &Path) -> PathBuf {
    let flat = program.join("Dependencies");
    if flat.is_dir() || !program.file_name().is_some_and(|s| s.eq_ignore_ascii_case("Program")) {
        flat
    } else {
        // The previous portable layout kept Program and Dependencies side by side.
        program.parent().unwrap_or(program).join("Dependencies")
    }
}

// Call before creating any threads or starting Tauri.
pub fn configure_webview(program: &Path) {
    let fixed = dependencies(program).join("WebView2");
    let key = "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER";
    if std::env::var_os(key).is_some_and(|dir| dir.is_empty() || !Path::new(&dir).join("msedgewebview2.exe").is_file()) {
        unsafe { std::env::remove_var(key) };
    }
    if std::env::var_os(key).is_none() && tauri::webview_version().is_err()
        && fixed.join("msedgewebview2.exe").is_file()
    {
        runtime::prepare_fixed(&fixed);
        unsafe { std::env::set_var(key, fixed) };
    }
}

#[tauri::command]
pub fn open_boosty() -> Result<(),String> {
    use windows::{Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL}, core::w};
    // This command deliberately accepts no user-supplied URL.
    let res=unsafe {ShellExecuteW(None,w!("open"),w!("https://boosty.to/shalfey_predskazatel"),None,None,SW_SHOWNORMAL)};
    if res.0 as isize <= 32 {
        Err("Не удалось открыть Boosty. Проверьте браузер по умолчанию.".into())
    } else { Ok(()) }
}
