//! Integration checks for the opt-in window-smoke build. The marker file must
//! contain the HWND of our isolated animated fixture. No desktop capture.
use super::*;
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const FIXTURE: &str = "Panevanta QA Motion Fixture";

fn on_ui<T: Send + 'static>(
    app: &AppHandle,
    f: impl FnOnce(&AppHandle) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (send, recv) = mpsc::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = send.send(f(&handle));
    })
    .map_err(|e| e.to_string())?;
    recv.recv_timeout(Duration::from_secs(5))
        .map_err(|e| e.to_string())?
}

fn window(app: &AppHandle, label: &str) -> Result<WebviewWindow, String> {
    app.get_webview_window(label)
        .ok_or_else(|| format!("missing {label}"))
}

fn check_view(app: &AppHandle, label: &'static str, visible: bool) -> Result<String, String> {
    let (send, recv) = mpsc::channel();
    on_ui(app, move |app| {
        let window = window(app, label)?;
        let shown = window.is_visible().map_err(|e| e.to_string())?;
        if shown != visible || (visible && window.is_minimized().map_err(|e| e.to_string())?) {
            return Err(format!(
                "{label} host visible={shown}, expected {visible} and restored"
            ));
        }
        window
            .with_webview(move |view| {
                let result = (|| unsafe {
                    let controller = view.controller();
                    let mut active = Default::default();
                    let mut menus = Default::default();
                    let mut bounds = Default::default();
                    controller
                        .IsVisible(&mut active)
                        .map_err(|e| e.to_string())?;
                    controller.Bounds(&mut bounds).map_err(|e| e.to_string())?;
                    controller
                        .CoreWebView2()
                        .and_then(|w| w.Settings())
                        .and_then(|s| s.AreDefaultContextMenusEnabled(&mut menus))
                        .map_err(|e| e.to_string())?;
                    let (width, height) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
                    if menus.as_bool()
                        || (visible && (!active.as_bool() || width <= 0 || height <= 0))
                    {
                        return Err(format!(
                            "{label}: active={} bounds={width}x{height} menus={}",
                            active.as_bool(),
                            menus.as_bool()
                        ));
                    }
                    Ok(format!("{label}={visible} {width}x{height}"))
                })();
                let _ = send.send(result);
            })
            .map_err(|e| e.to_string())
    })?;
    recv.recv_timeout(Duration::from_secs(4))
        .map_err(|e| e.to_string())?
}

fn ready(test: impl Fn() -> bool) -> Result<(), String> {
    let started = Instant::now();
    while !test() {
        if started.elapsed() > Duration::from_secs(12) {
            return Err("timeout".into());
        }
        thread::sleep(Duration::from_millis(30));
    }
    Ok(())
}

fn run(app: &AppHandle, expected: SourceId, report: &mut Vec<String>) -> Result<(), String> {
    let state = app.state::<Application>();
    let fixture = || {
        win::list_sources()
            .iter()
            .any(|s| s.id == expected && s.label == FIXTURE)
    };
    if !fixture() {
        return Err("no fixture".into());
    }
    ready(|| {
        state.main_ready.load(Ordering::Acquire)
            && state.tray_ready.load(Ordering::Acquire)
            && state.source.lock().unwrap().id == Some(expected)
    })?;
    let mut check = |stage: &str, compact: bool, tray: bool| -> Result<(), String> {
        thread::sleep(Duration::from_millis(300));
        let main = check_view(app, "main", !compact)?;
        let mini = check_view(app, COMPACT, compact)?;
        let menu = check_view(app, TRAY_PANEL, tray)?;
        let s = state.capture.status();
        report.push(format!(
            "{stage} {} overlay={} {main} {mini} {menu}",
            s.phase, s.overlay
        ));
        Ok(())
    };
    check("startup", false, false)?;
    for action in ["compact", "settings", "main"] {
        on_ui(app, |app| {
            *app.state::<Application>().tray_anchor.lock().unwrap() = Some((740, 740));
            request_tray(app);
            Ok(())
        })?;
        ready(|| {
            app.get_webview_window(TRAY_PANEL)
                .is_some_and(|w| w.is_visible().unwrap_or(false))
        })?;
        check("tray", action != "compact", true)?;
        on_ui(app, move |app| {
            tray_action(window(app, TRAY_PANEL)?, app.clone(), action)
        })?;
        check(action, action != "main", false)?;
    }
    for cycle in 0..4 {
        if !fixture() {
            return Err("fixture closed".into());
        }
        if cycle % 2 == 1 {
            on_ui(app, |app| show_compact_panel(app.clone()))?;
            check("compact before start", true, false)?;
        }
        on_ui(app, move |app| {
            toggle_session(app, &app.state::<Application>(), true, Some(expected))
        })?;
        ready(|| matches!(state.capture.phase(), "running" | "error"))?;
        let status = state.capture.status();
        if status.phase != "running" || status.bypassed || status.resets != 0 {
            return Err(status.message);
        }
        check("running", true, false)?;
        if cycle >= 2 {
            on_ui(app, show_main_window)?;
            check("running main", false, false)?;
            on_ui(app, |app| {
                if show_compact(app, true) {
                    Ok(())
                } else {
                    Err("expand".into())
                }
            })?;
            check("running details", true, false)?;
        }
        on_ui(app, |app| {
            stop(window(app, COMPACT)?, app.state());
            Ok(())
        })?;
        ready(|| {
            state.capture.phase() == "idle"
                && app
                    .get_webview_window("main")
                    .is_some_and(|w| w.is_visible().unwrap_or(false))
        })?;
        check("restored after stop", false, false)?;
    }
    Ok(())
}

pub fn start(app: AppHandle) {
    let dir = app.state::<Application>().program.clone();
    let Ok(marker) = fs::read_to_string(dir.join("panevanta-window-qa.once")) else {
        return;
    };
    let Ok(handle) = marker.trim().parse::<usize>() else {
        return;
    };
    thread::spawn(move || {
        let mut report = Vec::new();
        let result = run(
            &app,
            SourceId {
                handle,
                screen: false,
            },
            &mut report,
        );
        app.state::<Application>().capture.stop();
        report.push(format!("result={result:?}"));
        let _ = fs::write(dir.join("window-smoke-result.log"), report.join("\n"));
        app.exit(if result.is_ok() { 0 } else { 1 });
    });
}
