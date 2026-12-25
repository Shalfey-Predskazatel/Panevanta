#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod desktop;
mod cadence;
mod capture;
mod engine;
mod export;
mod nr;
mod preview;
#[cfg(test)]
mod replay;
mod sound;
mod win;
#[cfg(feature = "window-smoke")]
mod window_smoke;

use capture::{Controller, Settings, Status};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
};
use tauri::{
    AppHandle, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use win::{SavedSource, Source, SourceId};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND},
        System::Threading::{CreateEventW, CreateMutexW, INFINITE, SetEvent, WaitForSingleObject},
    },
    core::w,
};

const DEFAULT_HOTKEY: &str = "Shift+Alt+S";
const TRAY_ID: &str = "panevanta-tray";
const COMPACT: &str = "compact";
const TRAY_PANEL: &str = "tray";

fn disable_browser_context_menu(window: &WebviewWindow) -> tauri::Result<()> {
    window.with_webview(|webview| {
        let result = unsafe {
            webview
                .controller()
                .CoreWebView2()
                .and_then(|view| view.Settings())
                .and_then(|settings| settings.SetAreDefaultContextMenusEnabled(false))
        };
        if let Err(error) = result {
            eprintln!("Panevanta WebView2 context menu: {error}");
        }
    })
}

fn active_session(phase: &str) -> bool {
    matches!(phase, "starting" | "running")
}

const PANEL_VISIBILITY: &str = "panevanta-panel-visibility";

#[tauri::command]
fn panel_visible(window: WebviewWindow) -> bool {
    window.is_visible().unwrap_or(false)
}

fn hide_panel_window(window: &WebviewWindow) -> bool {
    end_peak_input(window);
    if window.label() == "main" {
        win::allow_main_visible(false);
        // Keep the WebView2 child attached. Hiding both layers separately can
        // leave the controller hidden after a quick stop/reopen of its host.
        if window.hide().is_err() {
            win::allow_main_visible(true);
            return false;
        }
    } else {
        if window.hide().is_err() {
            return false;
        }
        let _ = window.as_ref().hide();
    }
    let _ = window.app_handle().emit_to(window.label(), PANEL_VISIBILITY, false);
    true
}

fn set_compact_expanded(window: &WebviewWindow, expanded: bool) -> Result<(), String> {
    if !expanded {
        end_peak_input(window);
    }
    let state = window.state::<Application>();
    if state.compact_expanded.load(Ordering::Acquire) != expanded {
        let hwnd = window.hwnd().map_err(|error| error.to_string())?;
        let scale = window.scale_factor().map_err(|error| error.to_string())?;
        win::resize_compact(HWND(hwnd.0), scale, expanded).map_err(|error| error.to_string())?;
        state.compact_expanded.store(expanded, Ordering::Release);
    }
    sync_panel_window(window, state.capture.phase());
    Ok(())
}

fn show_compact(app: &AppHandle, expanded: bool) -> bool {
    let state = app.state::<Application>();
    if state.tuning.lock().unwrap().is_some_and(|test| !test.compact || !expanded) {
        return false;
    }
    let Some(window) = app.get_webview_window(COMPACT) else {
        return false;
    };
    let Ok(hwnd) = window.hwnd() else {
        return false;
    };
    let opening = !window.is_visible().unwrap_or(false);
    if let Some(source) = state.source.lock().unwrap().id
        && !state.compact_placed.swap(true, Ordering::Relaxed)
    {
        win::place_compact(HWND(hwnd.0), source);
    }
    if let Err(error) = set_compact_expanded(&window, expanded) {
        eprintln!("Panevanta compact size: {error}");
        return false;
    }
    let _ = app.emit_to(COMPACT, "panevanta-expand", (expanded, state.capture.status()));
    // Keep Tao's VISIBLE flag synchronized with the host. A bare ShowWindow
    // leaves it hidden in Tao; changing focusability on expand then hides the
    // actual HWND while the main window is already gone.
    if opening && let Err(error) = window.as_ref().show().and_then(|()| window.show()) {
        eprintln!("Panevanta compact window restore: {error}");
        return false;
    }
    let restoring = window.is_minimized().unwrap_or(false);
    if restoring || !window.is_visible().unwrap_or(false) {
        win::show_without_activation(HWND(hwnd.0));
    }
    if !window.is_visible().unwrap_or(false) {
        return false;
    }
    if opening {
        sync_panel_window(&window, state.capture.phase());
    }
    if let Some(main) = app.get_webview_window("main") {
        hide_panel_window(&main);
    }
    if opening || restoring {
        let _ = app.emit_to(COMPACT, PANEL_VISIBILITY, true);
        let _ = app.emit_to(COMPACT, "panevanta-window-opened", ());
    }
    true
}

fn watch_capture_windows(app: AppHandle) {
    std::thread::spawn(move || {
        let state = app.state::<Application>();
        let mut completed = 0;
        while let Some(next) = state.capture.wait_for_completion(completed) {
            completed = next;
            let handle = app.clone();
            if app
                .run_on_main_thread(move || {
                    let state = handle.state::<Application>();
                    let phase = state.capture.phase();
                    if capture_in_progress(phase) {
                        return;
                    }
                    // Wake the visible panel immediately. Its listener reads the
                    // current status, so a queued restart can supersede this stop.
                    let _ = handle.emit("panevanta-finished", ());
                    if let Some(compact) = handle.get_webview_window(COMPACT) {
                        sync_panel_window(&compact, phase);
                    }
                    if state.restore_after_stop.swap(false, Ordering::AcqRel) {
                        state.capture_windows.store(false, Ordering::Release);
                        if let Err(error) = show_main_window(&handle) {
                            let _ = handle.emit_to(COMPACT, "panevanta-error", error);
                        }
                        return;
                    }
                    if state.capture_windows.swap(false, Ordering::AcqRel)
                        && phase != "error"
                        && let Some(compact) = handle.get_webview_window(COMPACT)
                    {
                        hide_panel_window(&compact);
                    }
                    if let Some(main) = handle.get_webview_window("main") {
                        sync_visible_main(&main, phase);
                    }
                })
                .is_err()
            {
                return;
            }
        }
    });
}

fn show_main_window(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<Application>();
    if state.tuning.lock().unwrap().is_some_and(|test| test.compact) {
        return Err("Завершите автоподбор в мини-панели.".into());
    }
    if !state.main_ready.load(Ordering::Acquire) {
        return Err("Основное окно ещё загружается.".into());
    }
    let window = app
        .get_webview_window("main")
        .ok_or("Основное окно недоступно.")?;
    let phase = state.capture.phase();
    win::allow_main_visible(true);
    sync_panel_window(&window, phase);
    // Bring the renderer back before exposing the host. The order is also
    // important after minimizing first and then starting from the hotkey.
    if window.is_minimized().unwrap_or(false) {
        let _ = window.unminimize();
    }
    if let Err(error) = window.as_ref().show().and_then(|()| window.show()) {
        hide_panel_window(&window);
        return Err(format!("Не удалось открыть основное окно. {error}"));
    }
    if capture_in_progress(phase) {
        let hwnd = window.hwnd().map_err(|error| error.to_string())?;
        win::show_without_activation(HWND(hwnd.0));
    }
    let _ = window.with_webview(|view| unsafe {
        let _ = view.controller().NotifyParentWindowPositionChanged();
    });
    if let Some(compact) = app.get_webview_window(COMPACT) {
        hide_panel_window(&compact);
    }
    if !capture_in_progress(phase) && let Ok(hwnd) = window.hwnd() {
        let always_on_top = state.prefs.lock().unwrap().main_on_top;
        win::raise_main_window(HWND(hwnd.0), always_on_top);
        let _ = window.set_focus();
    }
    let _ = app.emit_to("main", PANEL_VISIBILITY, true);
    let _ = app.emit_to("main", "panevanta-window-opened", ());
    Ok(())
}

fn capture_in_progress(phase: &str) -> bool {
    active_session(phase) || phase == "stopping"
}

// Keep the EXE and shortcuts purple. Running windows follow the chosen palette.
fn app_mark(bytes: &[u8], size: u32, classic: bool) -> tauri::image::Image<'static> {
    let mut pixels = bytes.to_vec();
    if !classic {
        for p in pixels.chunks_exact_mut(4) {
            let gray = ((54 * u32::from(p[0]) + 183 * u32::from(p[1]) + 19 * u32::from(p[2]) + 128) >> 8) as u8;
            p[..3].fill(gray);
        }
    }
    tauri::image::Image::new_owned(pixels, size, size)
}
#[path="../taskbar.rs"] mod taskbar;
#[tauri::command]
fn palette_icon(window: WebviewWindow, dark: bool, classic: bool) -> Result<(), String> {
    if window.label() != "main" { return Ok(()); }
    let app = window.app_handle();
    let _ = dark; // Brightness and chroma are independent settings.
    let icon=app_mark(include_bytes!("../icons/mark64.rgba"),64,classic);
    window.set_icon(icon).map_err(|e|e.to_string())?;
    if let Some(tray)=app.tray_by_id(TRAY_ID) {
        let small=app_mark(include_bytes!("../icons/mark24.rgba"),24,classic);
        tray.set_icon(Some(small)).map_err(|e|e.to_string())?;
    }
    Ok(())
}

fn install_tray(app: &tauri::App) -> tauri::Result<()> {
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("RTX Screen Enhancer")
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button,
                button_state: MouseButtonState::Up,
                position,
                rect,
                ..
            } = event
            {
                let app = tray.app_handle();
                if button == MouseButton::Left {
                    let state = app.state::<Application>();
                    let owner = *state.tuning.lock().unwrap();
                    let compact = owner.map_or_else(|| active_session(state.capture.phase()), |test| test.compact);
                    if compact {
                        let details = owner.is_some() || (state.compact_expanded.load(Ordering::Acquire)
                            && app.get_webview_window(COMPACT).is_some_and(|w| w.is_visible().unwrap_or(false)));
                        if show_compact(app, details) {
                            play_panel_transition(app, sound::Cue::TrayCompact);
                            return;
                        }
                    }
                    match show_main_window(app) {
                        Ok(()) => play_panel_transition(app, sound::Cue::TrayMain),
                        Err(error) => {
                            let _ = app.emit("panevanta-error", error);
                            play_panel_transition(app, sound::Cue::Error);
                        }
                    }
                } else if button == MouseButton::Right {
                    let origin = rect.position.to_physical::<f64>(1.);
                    let size = rect.size.to_physical::<f64>(1.);
                    let anchor = if size.width > 0. && size.height > 0. {
                        (
                            (origin.x + size.width / 2.) as i32,
                            (origin.y + size.height / 2.) as i32,
                        )
                    } else {
                        (position.x as i32, position.y as i32)
                    };
                    let state = app.state::<Application>();
                    *state.tray_anchor.lock().unwrap() = Some(anchor);
                    if state.tray_ready.load(Ordering::Acquire) {
                        request_tray(app);
                    }
                }
            }
        });
    tray = tray.icon(tauri::image::Image::new_owned(include_bytes!("../icons/mark24.rgba").to_vec(),24,24));
    tray.build(app)?;
    Ok(())
}

fn request_tray(app: &AppHandle) {
    let state = app.state::<Application>();
    if state.tray_anchor.lock().unwrap().is_some() {
        let _ = app.emit_to(TRAY_PANEL, "panevanta-tray-opening", state.capture.summary());
    }
}

#[tauri::command]
fn present_tray(window: WebviewWindow) -> Result<(), String> {
    if window.label() != TRAY_PANEL {
        return Err("Меню недоступно.".into());
    }
    let app = window.app_handle();
    let Some((x, y)) = app
        .state::<Application>()
        .tray_anchor
        .lock()
        .unwrap()
        .take()
    else {
        return Ok(());
    };
    let area = win::tray_bounds(x, y);
    if let Ok(hwnd) = window.hwnd() {
        win::position_tray(HWND(hwnd.0), area, x, y);
    }
    let opening = !window.is_visible().unwrap_or(false);
    if opening {
        window.show().and_then(|()| window.as_ref().show()).map_err(|error| error.to_string())?;
        play_panel_transition(app, sound::Cue::TrayOpen);
    }
    let _ = app.emit_to(TRAY_PANEL, PANEL_VISIBILITY, true);
    if !window.is_focused().unwrap_or(false) {
        let _ = window.set_focus();
    }
    Ok(())
}

#[tauri::command]
fn tray_ready(window: WebviewWindow, app: AppHandle, state: State<'_, Application>) {
    if window.label() == TRAY_PANEL {
        state.tray_ready.store(true, Ordering::Release);
        request_tray(&app);
    }
}

#[tauri::command]
fn tray_action(window: WebviewWindow, app: AppHandle, action: &str) -> Result<(), String> {
    if window.label() != TRAY_PANEL {
        return Err("Меню недоступно.".into());
    }
    let state = app.state::<Application>();
    match action {
        "hide" => play_panel_transition(&app, sound::Cue::TrayDismiss),
        "main" => {
            show_main_window(&app)?;
            play_panel_transition(&app, sound::Cue::TrayMain);
        }
        "compact" => {
            if !show_compact(&app, false) {
                return Err("Панель недоступна во время автоподбора.".into());
            }
            play_panel_transition(&app, sound::Cue::TrayCompact);
        }
        "settings" => {
            if !show_compact(&app, true) {
                return Err("Панель недоступна во время автоподбора.".into());
            }
            play_panel_transition(&app, sound::Cue::TrayDetails);
        }
        "start" => toggle_session(&app, &state, true, None)?,
        "stop" => {
            if state.tuning.lock().unwrap().is_some() {
                return Err("Завершите автоподбор в его окне.".into());
            }
            state.capture.stop();
        }
        "quit" => {
            if export::busy(){
                let _=window.hide();
                show_main_window(&app)?;
                return app.emit_to("main","export-close-request",()).map_err(|e|e.to_string())
            }
            let enabled = state.prefs.lock().unwrap().sound;
            if window.hide().is_ok() {
                let _ = window.app_handle().emit_to(TRAY_PANEL, PANEL_VISIBILITY, false);
            }
            tauri::async_runtime::spawn_blocking(move || {
                sound::Cue::TrayExit.play_to_end(enabled);
                app.exit(0);
            });
            return Ok(());
        }
        _ => return Err("Неизвестная команда.".into()),
    }
    if window.hide().is_ok() {
        let _ = window.app_handle().emit_to(TRAY_PANEL, PANEL_VISIBILITY, false);
    }
    Ok(())
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct Preferences {
    settings: Settings,
    hotkey: String,
    theme: String,
    classic_palette: bool,
    metrics: bool,
    sound: bool,
    motion: bool,
    main_on_top: bool,
    last_multiplier: i32,
    source_window: Option<SavedSource>,
    source_screen: Option<SavedSource>,
    source_mode_screen: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            settings: Settings::default(),
            hotkey: DEFAULT_HOTKEY.into(),
            theme: "system".into(),
            classic_palette: true,
            metrics: true,
            sound: true,
            motion: true,
            main_on_top: true,
            last_multiplier: 4,
            source_window: None,
            source_screen: None,
            source_mode_screen: true,
        }
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize)]
struct Selection {
    id: Option<SourceId>,
    revision: u64,
}

impl Selection {
    fn change(&mut self, next: Option<SourceId>) -> bool {
        if self.id == next {
            return false;
        }
        self.id = next;
        self.revision += 1;
        true
    }

    // An older enumeration must never override a later explicit selection.
    fn restore(&mut self, revision: u64, candidate: Option<SourceId>) -> bool {
        self.revision == revision && self.change(candidate)
    }
}

#[derive(Clone, Copy)]
struct Tuning {
    source: SourceId,
    compact: bool,
}

struct Application {
    capture: Controller,
    program: PathBuf,
    prefs: Mutex<Preferences>,
    source: Mutex<Selection>,
    shortcut: Mutex<Option<Shortcut>>,
    shortcut_changes: tauri::async_runtime::Mutex<()>,
    tuning: Mutex<Option<Tuning>>,
    nr_available: std::sync::OnceLock<bool>,
    compact_expanded: AtomicBool,
    compact_placed: AtomicBool,
    peak_editor: AtomicU8,
    capture_windows: AtomicBool,
    restore_after_stop: AtomicBool,
    main_ready: AtomicBool,
    shortcut_warning: AtomicBool,
    reopen_pending: AtomicBool,
    tray_ready: AtomicBool,
    tray_anchor: Mutex<Option<(i32, i32)>>,
}

impl Application {
    fn nr_available(&self) -> bool {
        *self.nr_available.get_or_init(|| nr::runtime(&self.program).is_some())
    }

    fn effective(&self, settings: Settings) -> Settings {
        Settings {
            nr: settings.nr && self.nr_available(),
            ..settings
        }
    }

    fn toggle(&self, panel: usize, start_only: bool, expected: Option<SourceId>) -> Result<(), String> {
        if export::busy(){return Err("Дождитесь окончания экспорта файла.".into())}
        let source = self.source.lock().unwrap().id;
        if expected.is_some() && source != expected {
            return Err("Источник уже изменился. Проверьте выбранное окно.".into());
        }
        let settings = self.prefs.lock().unwrap().settings;
        self.capture.toggle(source, self.effective(settings), panel, start_only)
    }

    fn save(&self, prefs: &Preferences) -> Result<(), String> {
        let dir = self.program.join("settings");
        let scratch = dir.join("panevanta.pending.json");
        let payload = serde_json::to_vec_pretty(prefs).map_err(|error| error.to_string())?;
        fs::create_dir_all(&dir)
            .and_then(|_| fs::write(&scratch, payload))
            .and_then(|_| fs::rename(scratch, dir.join("panevanta.json")))
            .map_err(|error| format!("Не удалось записать настройки. {error}"))
    }
}

// A single invalid field in a portable profile must not reset the entire
// profile. Test fields against the same serde definitions as a full import.
fn recover_preferences(data: &[u8]) -> Option<Preferences> {
    use serde_json::{Value, json};
    let mut root = serde_json::from_slice::<Value>(data).ok()?;
    let fields = root.as_object_mut()?;
    if let Some(settings) = fields.get_mut("settings").and_then(Value::as_object_mut) {
        settings.retain(|name, value| {
            serde_json::from_value::<Settings>(json!({ (name): value })).is_ok()
        });
    }
    fields.retain(|name, value| {
        serde_json::from_value::<Preferences>(json!({ (name): value })).is_ok()
    });
    serde_json::from_value(root).ok()
}

fn read_profile(program: &Path) -> Option<Preferences> {
    let dir = program.join("settings");
    let data = fs::read(dir.join("panevanta.json")).ok();
    if let Some(bytes) = &data {
        if let Ok(prefs) = serde_json::from_slice::<Preferences>(bytes) {
            return Some(prefs);
        }
        // A small recovery copy preserves the original content before any future save.
        let backup = dir.join("panevanta.invalid.json");
        if fs::read(&backup).ok().as_ref() != Some(bytes)
            && let Err(error) = fs::write(backup, bytes)
        {
            eprintln!("Panevanta settings backup: {error}");
        }
    }
    let pending = fs::read(dir.join("panevanta.pending.json")).ok();
    pending.as_deref().and_then(|bytes| serde_json::from_slice::<Preferences>(bytes).ok())
        .or_else(|| data.as_deref().and_then(recover_preferences))
        .or_else(|| pending.as_deref().and_then(recover_preferences))
}

fn load_preferences(program: &Path) -> Preferences {
    let mut prefs: Preferences = read_profile(program).unwrap_or_else(|| {
            let old = fs::read_to_string(program.join("settings/hotkey.txt"))
                .ok()
                .and_then(|text| {
                    let (mods, key) = text.trim().split_once(',')?;
                    let (mods, key) = (mods.parse::<u32>().ok()?, key.parse::<u32>().ok()?);
                    let key = match key {
                        48..=57 | 65..=90 => char::from_u32(key)?.to_string(),
                        112..=135 => format!("F{}", key - 111),
                        _ => return None,
                    };
                    let mut parts = Vec::new();
                    if mods & 4 != 0 {
                        parts.push("Shift");
                    }
                    if mods & 2 != 0 {
                        parts.push("Ctrl");
                    }
                    if mods & 1 != 0 {
                        parts.push("Alt");
                    }
                    if parts.is_empty() {
                        return None;
                    }
                    parts.push(&key);
                    Some(parts.join("+"))
                });
            Preferences {
                hotkey: old.unwrap_or_else(|| DEFAULT_HOTKEY.into()),
                ..Default::default()
            }
        });
    prefs.settings = prefs.settings.normalized();
    if prefs.settings.multiplier != 1 {
        prefs.last_multiplier = prefs.settings.multiplier;
    } else if ![0, 2, 3, 4, 5, 6, 9].contains(&prefs.last_multiplier) {
        prefs.last_multiplier = 4;
    }
    if !["system", "dark", "light"].contains(&prefs.theme.as_str()) {
        prefs.theme = "system".into();
    }
    if prefs.hotkey.parse::<Shortcut>().is_err() {
        prefs.hotkey = DEFAULT_HOTKEY.into();
    }
    prefs
}

#[tauri::command]
async fn sources(
    streamer: bool,
    state: State<'_, Application>,
    window: WebviewWindow,
) -> Result<(Vec<Source>, Selection), String> {
    let initial = *state.source.lock().unwrap();
    let (screen, saved) = {
        let prefs = state.prefs.lock().unwrap();
        if !streamer && prefs.source_mode_screen {
            (true, prefs.source_screen.clone())
        } else {
            (false, prefs.source_window.clone())
        }
    };
    let (sources, restored) = tauri::async_runtime::spawn_blocking(move || {
        let sources = win::list_sources();
        let restored = initial.id
            .filter(|id| id.screen == screen && sources.iter().any(|s| s.id == *id))
            .or_else(|| saved.and_then(|saved| saved.find(&sources)))
            .or_else(|| sources.iter().find(|item| screen && item.id.screen).map(|item| item.id));
        (sources, restored)
    }).await.map_err(|error| error.to_string())?;
    let allow_restore = state.tuning.lock().unwrap().is_none()
        && state.prefs.lock().unwrap().settings.streamer == streamer;
    let mut current = state.source.lock().unwrap();
    let changed = allow_restore && !capture_in_progress(state.capture.phase())
        && current.restore(initial.revision, restored);
    let selection = *current;
    drop(current);
    if changed {
        notify_selection(&window, selection);
    }
    Ok((sources, selection))
}

fn notify_selection(window: &WebviewWindow, selection: Selection) {
    let other = if window.label() == COMPACT { "main" } else { COMPACT };
    let _ = window.app_handle().emit_to(other, "panevanta-source", selection);
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    #[test]
    fn a_slow_source_refresh_does_not_replace_a_new_selection() {
        let mut selected = Selection::default();
        let monitor = SourceId { handle: 0x44, screen: true };
        let video = SourceId { handle: 0x55, screen: false };
        assert!(selected.change(Some(monitor)));
        let slow = selected.revision;
        assert!(selected.change(Some(video)));
        assert!(!selected.restore(slow, Some(monitor)));
        assert!(!selected.restore(slow, None));
        assert_eq!(selected.id, Some(video));
        assert!(!selected.change(Some(video)));
        assert_eq!(selected.revision, slow + 1);
        assert!(selected.restore(selected.revision, None));
        assert_eq!(selected.id, None);
    }

    #[test]
    fn tuning_rejects_stale_results_and_preserves_non_measured_fields() {
        let current = Settings {
            input: 0, peak: 508, nr: true, nr_style: 1, nr_tone: 56, nr_resolution: 720,
            quality: 2, scale: 1.25, ..Settings::default()
        };
        let trial = Settings {
            input: 144, peak: 280, nr_style: 2, nr_tone: 100, nr: false, nr_resolution: 480,
            multiplier: 1, height: 900, quality: 0, sr: false, scale: 1.5, ..current
        };
        assert!(measured_profile(current, Settings { peak: 800, ..current }, trial, true).is_err());
        let next = measured_profile(current, current, trial, false).unwrap();
        assert_eq!(next, Settings { multiplier: 1, height: 900, sr: false, ..current });
        assert!(!measured_profile(current, current, trial, true).unwrap().nr);
    }

    #[test]
    fn damaged_fields_preserve_other_user_choices() {
        let prefs = recover_preferences(br#"{"settings":{"nr":false,"input":60,"multiplier":"?","peak":460},"motion":"no","theme":"dark","hotkey":"Ctrl+KeyK","sound":false}"#).unwrap();
        assert_eq!(prefs.theme, "dark");
        assert!(prefs.classic_palette);
        let saved = recover_preferences(br#"{"classicPalette":false,"theme":"light"}"#).unwrap();
        assert!(!saved.classic_palette);
        assert_eq!(serde_json::to_value(saved).unwrap()["classicPalette"],false);
        assert_eq!(prefs.hotkey, "Ctrl+KeyK");
        assert!(!prefs.sound && prefs.motion && !prefs.settings.nr);
        assert_eq!(prefs.settings.input, 60);
        assert_eq!(prefs.settings.peak, 460);
        assert_eq!(prefs.settings.multiplier, Settings::default().multiplier);
        assert!(recover_preferences(b"{").is_none());
    }

    #[test]
    fn valid_profile_wins_and_pending_file_recovers_an_interrupted_save() {
        let folder = std::env::temp_dir().join(format!("panevanta-profile-{}-{}", std::process::id(), win::qpc()));
        let dir = folder.join("settings");
        fs::create_dir_all(&dir).unwrap();
        let profile = dir.join("panevanta.json");
        let pending = dir.join("panevanta.pending.json");
        let backup = dir.join("panevanta.invalid.json");
        fs::write(&pending, br#"{"theme":"light","settings":{"peak":550}}"#).unwrap();
        assert_eq!(load_preferences(&folder).settings.peak, 550);
        fs::write(&profile, br#"{"theme":"dark","settings":{"peak":375}}"#).unwrap();
        assert_eq!(load_preferences(&folder).settings.peak, 375);
        assert!(!backup.exists());
        fs::write(&profile, b"{").unwrap();
        assert_eq!(load_preferences(&folder).theme, "light");
        assert_eq!(fs::read(&backup).unwrap(), b"{");
        assert_eq!(fs::read(&profile).unwrap(), b"{");
        for file in [profile, pending, backup] {
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(dir).unwrap();
        fs::remove_dir(folder).unwrap();
    }
}

#[tauri::command]
fn select_source(
    source: SourceId,
    streamer: bool,
    window: WebviewWindow,
    state: State<'_, Application>,
) -> Result<(Selection, Option<String>), String> {
    if capture_in_progress(state.capture.phase()) || state.tuning.lock().unwrap().is_some() {
        return Err("Завершите обработку перед сменой источника.".into());
    }
    let saved = SavedSource::from_id(source).ok_or("Источник уже недоступен. Обновите список.")?;
    let mut prefs = state.prefs.lock().unwrap();
    if prefs.settings.streamer != streamer || (streamer && source.screen) {
        return Err("Режим захвата изменился. Обновите список источников.".into());
    }
    if source.screen {
        prefs.source_screen = Some(saved);
    } else {
        prefs.source_window = Some(saved);
    }
    if !streamer {
        prefs.source_mode_screen = source.screen;
    }
    let mut current = state.source.lock().unwrap();
    let changed = current.change(Some(source));
    let selection = *current;
    drop(current);
    let warning = state.save(&prefs).err();
    drop(prefs);
    if changed {
        notify_selection(&window, selection);
    }
    Ok((selection, warning))
}

#[tauri::command]
fn preferences(state: State<'_, Application>) -> Preferences {
    state.prefs.lock().unwrap().clone()
}

#[tauri::command]
async fn nr_available(app: AppHandle) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<Application>().nr_available())
        .await.map_err(|error| error.to_string())
}

#[tauri::command]
fn status(state: State<'_, Application>) -> Status {
    state.capture.status()
}

#[tauri::command]
fn status_summary(state: State<'_, Application>) -> capture::StatusSummary {
    state.capture.summary()
}

#[tauri::command]
fn toggle(
    app: AppHandle,
    state: State<'_, Application>,
    start_only: Option<bool>,
    expected: Option<SourceId>,
) -> Result<(), String> {
    toggle_session(&app, &state, start_only.unwrap_or(false), expected)
}

fn toggle_session(app: &AppHandle, state: &Application, start_only: bool, expected: Option<SourceId>) -> Result<(), String> {
    if state.tuning.lock().unwrap().is_some() {
        return Err("Сначала завершите автоподбор.".into());
    }
    let main = app
        .get_webview_window("main")
        .ok_or("Панель RTX Screen Enhancer недоступна.")?;
    let main_hwnd = main.hwnd().map_err(|error| error.to_string())?.0 as usize;
    let panel = app
        .get_webview_window(COMPACT)
        .and_then(|window| window.hwnd().ok())
        .map_or(main_hwnd, |hwnd| hwnd.0 as usize);
    let already_active = active_session(state.capture.phase());
    state.toggle(panel, start_only, expected)?;
    let phase = state.capture.phase();
    if !already_active && active_session(phase) {
        state.capture_windows.store(true, Ordering::Release);
        state.restore_after_stop.store(false, Ordering::Release);
        let source = state.source.lock().unwrap().id;
        if let Some(source) = source {
            source.return_focus_from(main_hwnd);
            source.return_focus_from(panel);
            if let Some(hwnd) = app.get_webview_window(TRAY_PANEL).and_then(|w| w.hwnd().ok()) {
                source.return_focus_from(hwnd.0 as usize);
            }
        }
        sync_panel_window(&main, phase);
        let keep_details = state.compact_expanded.load(Ordering::Acquire)
            && app.get_webview_window(COMPACT).is_some_and(|w| w.is_visible().unwrap_or(false));
        if !show_compact(app, keep_details) {
            show_main_window(app)?;
        }
    } else {
        sync_panel_window(&main, phase);
    }
    Ok(())
}

#[tauri::command]
fn show_full_settings(app: AppHandle) -> Result<(), String> {
    show_main_window(&app)?;
    play_panel_transition(&app, sound::Cue::FullPanel);
    Ok(())
}

#[tauri::command]
fn show_compact_panel(app: AppHandle) -> Result<(), String> {
    if !show_compact(&app, false) {
        return Err("Мини-панель сейчас недоступна.".into());
    }
    play_panel_transition(&app, sound::Cue::Compact);
    Ok(())
}

fn play_panel_transition(app: &AppHandle, cue: sound::Cue) {
    let enabled = app.state::<Application>().prefs.lock().unwrap().sound;
    cue.play(enabled);
}

#[tauri::command]
fn drag_compact(window: WebviewWindow, action: &str) -> Result<(), String> {
    if window.label() != COMPACT || !matches!(action, "begin" | "move" | "finish" | "end") {
        return Err("Панель недоступна.".into());
    }
    let hwnd = window.hwnd().map_err(|error| error.to_string())?;
    win::drag_compact(HWND(hwnd.0), action).map_err(|error| error.to_string())?;
    let cue = match action {
        "begin" => sound::Cue::DragBegin,
        "finish" => sound::Cue::DragFinish,
        "end" => sound::Cue::DragCancel,
        _ => return Ok(()),
    };
    play_panel_transition(window.app_handle(), cue);
    Ok(())
}

#[tauri::command]
fn panel_ready(window: WebviewWindow, state: State<'_, Application>) {
    if window.label() != "main" || state.main_ready.swap(true, Ordering::SeqCst) {
        return;
    }
    notify_shortcut_warning(window.app_handle(), &state);
    if state.reopen_pending.swap(false, Ordering::AcqRel) {
        show_reopened(window.app_handle());
    } else if !active_session(state.capture.phase()) {
        match show_main_window(window.app_handle()) {
            Ok(()) => play_panel_transition(window.app_handle(), sound::Cue::FirstOpen),
            Err(error) => eprintln!("Panevanta main window startup: {error}"),
        }
    }
}

fn notify_shortcut_warning(app: &AppHandle, state: &Application) {
    if state.main_ready.load(Ordering::SeqCst)
        && state.shortcut_warning.swap(false, Ordering::SeqCst)
    {
        let _ = app.emit_to("main", "panevanta-error", "Горячая клавиша занята. Выберите другую комбинацию.");
    }
}

#[tauri::command]
fn compact_expanded(state: State<'_, Application>) -> bool {
    state.compact_expanded.load(Ordering::Acquire)
}

#[tauri::command]
fn compact_details(window: WebviewWindow, expanded: bool) -> Result<(), String> {
    if window.label() != COMPACT {
        return Err("Панель недоступна.".into());
    }
    if window.state::<Application>().tuning.lock().unwrap().is_some() {
        return Err("Сначала завершите автоподбор.".into());
    }
    set_compact_expanded(&window, expanded)
}

#[tauri::command]
fn hide_compact(window: WebviewWindow) {
    if window.label() == COMPACT {
        if cancel_owned_tuning(&window) {
            return;
        }
        play_panel_transition(window.app_handle(), sound::Cue::CompactHide);
        hide_panel_window(&window);
    }
}

fn cancel_owned_tuning(window: &WebviewWindow) -> bool {
    let owner = window.state::<Application>().tuning.lock().unwrap()
        .is_some_and(|test| test.compact == (window.label() == COMPACT));
    if owner {
        let _ = window.app_handle().emit_to(window.label(), "panevanta-cancel-tuning", ());
    }
    owner
}

#[tauri::command]
fn stop(window: WebviewWindow, state: State<'_, Application>) {
    if state.tuning.lock().unwrap().is_some_and(|test| test.compact != (window.label() == COMPACT)) {
        return;
    }
    if window.label() == COMPACT && state.tuning.lock().unwrap().is_none()
        && active_session(state.capture.phase()) {
        state.restore_after_stop.store(true, Ordering::Release);
    }
    state.capture.stop();
}

#[tauri::command]
fn sync_panel_focus(window: WebviewWindow, state: State<'_, Application>) {
    if window.label() == "main" {
        sync_visible_main(&window, state.capture.phase());
    }
}

fn sync_visible_main(window: &WebviewWindow, phase: &str) {
    if window.is_visible().unwrap_or(false) {
        sync_panel_window(window, phase);
    } else {
        win::block_panel_activation(capture_in_progress(phase));
    }
}

fn peak_owner(window: &WebviewWindow) -> u8 {
    match window.label() {
        "main" => 1,
        COMPACT => 2,
        _ => 0,
    }
}

fn end_peak_input(window: &WebviewWindow) {
    let state = window.state::<Application>();
    let owner = peak_owner(window);
    if owner == 0 || state.peak_editor.compare_exchange(owner, 0, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return;
    }
    let phase = state.capture.phase();
    if capture_in_progress(phase) && let Ok(hwnd) = window.hwnd() {
        let source = state.source.lock().unwrap().id;
        if let Some(source) = source {
            source.return_focus_from(hwnd.0 as usize);
        }
    }
    sync_panel_window(window, phase);
}

// Explicit numeric input is the only exception to non-activating controls.
// The panel stays excluded from capture throughout the edit.
#[tauri::command]
fn peak_input(window: WebviewWindow, state: State<'_, Application>, editing: bool) -> Result<(), String> {
    if !editing {
        end_peak_input(&window);
        return Ok(());
    }
    let owner = peak_owner(&window);
    if owner == 0 || !window.is_visible().unwrap_or(false)
        || (owner == 2 && !state.compact_expanded.load(Ordering::Acquire))
        || state.tuning.lock().unwrap().is_some()
    {
        return Err("Откройте настройки RTX HDR для ввода яркости.".into());
    }
    let phase = state.capture.phase();
    if !capture_in_progress(phase) {
        return Ok(());
    }
    state.peak_editor.store(owner, Ordering::Release);
    sync_panel_window(&window, phase);
    if window.set_focus().and_then(|()| window.as_ref().set_focus()).is_err()
        || !window.is_focused().unwrap_or(false)
    {
        end_peak_input(&window);
        return Err("Не удалось передать фокус полю яркости. Нажмите на поле ещё раз.".into());
    }
    Ok(())
}

fn sync_panel_window(window: &WebviewWindow, phase: &str) {
    let state = window.state::<Application>();
    let editing = state.peak_editor.load(Ordering::Acquire) == peak_owner(window);
    if window.label() == COMPACT {
        let expanded = state.compact_expanded.load(Ordering::Acquire);
        let blocked = !expanded || (capture_in_progress(phase) && !editing);
        let _ = window.set_focusable(!blocked);
        if let Ok(hwnd) = window.hwnd() {
            win::block_compact_activation(HWND(hwnd.0), blocked);
        }
        return;
    }
    let running = capture_in_progress(phase);
    win::block_panel_activation(running && !editing);
    let _ = window.set_focusable(!running || editing);
    let _ = window.set_content_protected(running);
    if !running {
        let on_top = window.app_handle().state::<Application>().prefs.lock().unwrap().main_on_top;
        let _ = window.set_always_on_top(on_top);
    }
}

#[tauri::command]
fn begin_tuning(window: WebviewWindow, state: State<'_, Application>, source: SourceId, before: Settings) -> Result<(), String> {
    let mut tuning = state.tuning.lock().unwrap();
    if export::busy() || tuning.is_some() || !matches!(state.capture.phase(), "idle" | "error") {
        return Err("Остановите текущую обработку перед автоподбором.".into());
    }
    if state.prefs.lock().unwrap().settings != before || state.source.lock().unwrap().id != Some(source) {
        return Err("Источник изменился. Откройте автоподбор заново.".into());
    }
    if source.screen
        || !win::list_sources()
            .iter()
            .any(|candidate| candidate.id == source)
    {
        return Err("Выберите открытое окно с воспроизводящимся видео или игрой.".into());
    }
    state.restore_after_stop.store(false, Ordering::Release);
    *tuning = Some(Tuning { source, compact: window.label() == COMPACT });
    Ok(())
}

#[tauri::command]
fn test_profile(
    window: WebviewWindow,
    state: State<'_, Application>,
    settings: Settings,
) -> Result<(), String> {
    let test = state.tuning.lock().unwrap().ok_or("Автоподбор завершён.")?;
    if test.compact != (window.label() == COMPACT) {
        return Err("Автоподбор открыт в другом окне.".into());
    }
    let source = test.source;
    if !matches!(state.capture.phase(), "idle" | "error") {
        return Err("Дождитесь остановки предыдущего теста.".into());
    }
    let settings = settings.validated()?;
    if settings.nr && !state.nr_available() {
        return Err("Недоступна библиотека DLSS 5 NR.".into());
    }
    let main = window.hwnd().map_err(|error| error.to_string())?.0 as usize;
    state.capture.configure(settings, false);
    state.capture.toggle(Some(source), settings, main, true)?;
    sync_panel_window(&window, state.capture.phase());
    source.return_focus_from(main);
    Ok(())
}

#[tauri::command]
fn end_tuning(window: WebviewWindow, state: State<'_, Application>) {
    let owner = state.tuning.lock().unwrap().take_if(|test| test.compact == (window.label() == COMPACT));
    if owner.is_some() {
        state.capture.stop();
        let prefs = state.prefs.lock().unwrap();
        state.capture.configure(state.effective(prefs.settings), prefs.sound);
        drop(prefs);
        sync_panel_window(&window, state.capture.phase());
    }
}

fn measured_profile(current: Settings, before: Settings, trial: Settings, nr_available: bool) -> Result<Settings, String> {
    if current != before {
        return Err("Настройки уже изменены. Повторите замер для новых параметров.".into());
    }
    let nr = if nr_available { trial.nr } else { current.nr };
    Settings {
        height: trial.height,
        multiplier: trial.multiplier,
        quality: if trial.multiplier != 1 { trial.quality } else { current.quality },
        sr: trial.sr,
        scale: if trial.sr { trial.scale } else { current.scale },
        hdr: trial.hdr,
        nr,
        nr_resolution: if nr && nr_available { trial.nr_resolution } else { current.nr_resolution },
        nr_passes: if nr && nr_available { trial.nr_passes } else { current.nr_passes },
        ..current
    }.validated()
}

#[tauri::command]
fn apply_tuning(
    app: AppHandle, window: WebviewWindow, state: State<'_, Application>,
    source: SourceId, before: Settings, trial: Settings,
) -> Result<Preferences, String> {
    if state.tuning.lock().unwrap().is_some() || active_session(state.capture.phase()) {
        return Err("Завершите текущий сеанс перед применением замера.".into());
    }
    let mut prefs = state.prefs.lock().unwrap();
    if source.screen || state.source.lock().unwrap().id != Some(source) || source.bounds().is_none() {
        return Err("Окно изменилось или закрылось. Выберите его и повторите замер.".into());
    }
    let mut next = prefs.clone();
    next.settings = measured_profile(prefs.settings, before, trial, state.nr_available())?;
    if next.settings.multiplier != 1 {
        next.last_multiplier = next.settings.multiplier;
    }
    state.save(&next)?;
    *prefs = next.clone();
    drop(prefs);
    sync_preferences(&app, window.label(), &next);
    Ok(next)
}

#[tauri::command]
fn update_preferences(
    window: WebviewWindow,
    theme: Option<String>,
    classic_palette: Option<bool>,
    metrics: Option<bool>,
    sound: Option<bool>,
    motion: Option<bool>,
    main_on_top: Option<bool>,
    state: State<'_, Application>,
) -> Result<(Preferences, Option<String>), String> {
    if state.tuning.lock().unwrap().is_some() {
        return Err("Завершите автоподбор перед изменением настроек.".into());
    }
    if theme
        .as_deref()
        .is_some_and(|value| !["system", "dark", "light"].contains(&value))
    {
        return Err("Неизвестная тема.".into());
    }
    let mut prefs = state.prefs.lock().unwrap();
    let sound_changed = sound.is_some_and(|enabled| enabled != prefs.sound);
    if let Some(theme) = theme {
        prefs.theme = theme;
    }
    prefs.classic_palette = classic_palette.unwrap_or(prefs.classic_palette);
    prefs.metrics = metrics.unwrap_or(prefs.metrics);
    prefs.sound = sound.unwrap_or(prefs.sound);
    prefs.motion = motion.unwrap_or(prefs.motion);
    prefs.main_on_top = main_on_top.unwrap_or(prefs.main_on_top);
    if sound_changed {
        state.capture.set_sound(prefs.sound);
    }
    let warning = state.save(&prefs).err();
    let updated = prefs.clone();
    drop(prefs);
    if sound_changed {
        (if updated.sound {
            sound::Cue::SoundOn
        } else {
            sound::Cue::SoundOff
        })
        .play(true);
    }
    if main_on_top.is_some()
        && !capture_in_progress(state.capture.phase())
        && let Some(main) = window.app_handle().get_webview_window("main")
    {
        let _ = main.set_always_on_top(updated.main_on_top);
    }
    sync_preferences(window.app_handle(), window.label(), &updated);
    Ok((updated, warning))
}

fn sync_preferences(app: &AppHandle, sender: &str, prefs: &Preferences) {
    for label in ["main", COMPACT, TRAY_PANEL] {
        if label != sender {
            let _ = app.emit_to(label, "panevanta-preferences", prefs);
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "field", content = "value", rename_all = "camelCase")]
enum QuickEdit {
    Vfg(bool),
    Sr(bool),
    Hdr(bool),
    Nr(bool),
    Height(i32),
    NrResolution(i32),
    NrStyle(u32),
    NrDetail(bool),
    Input(i32),
    Multiplier(i32),
    Quality(i32),
    Scale(f32),
    Peak(i32),
    NrTone(i32),
    NrStructure(i32),
    NrSkin(i32),
    NrPasses(u32),
    NrAutoMask(bool),
    NrUiCorrection(bool),
    Streamer(bool),
}

#[tauri::command]
fn update_quick(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Application>,
    edit: QuickEdit,
) -> Result<(Preferences, Option<String>), String> {
    if state.tuning.lock().unwrap().is_some() {
        return Err("Завершите автоподбор перед изменением настроек.".into());
    }
    let mut prefs = state.prefs.lock().unwrap();
    let mut settings = prefs.settings;
    match edit {
        QuickEdit::Vfg(on) => {
            if settings.multiplier != 1 {
                prefs.last_multiplier = settings.multiplier;
            }
            settings.multiplier = if on { prefs.last_multiplier } else { 1 };
        }
        QuickEdit::Sr(on) => settings.sr = on,
        QuickEdit::Hdr(on) => settings.hdr = on,
        QuickEdit::Nr(on) => settings.nr = on,
        QuickEdit::Height(height) => settings.height = height,
        QuickEdit::NrResolution(height) => settings.nr_resolution = height,
        QuickEdit::NrStyle(style) => settings.nr_style = style,
        QuickEdit::NrDetail(on) => settings.nr_detail = on,
        QuickEdit::Input(value) => settings.input = value,
        QuickEdit::Multiplier(value) => settings.multiplier = value,
        QuickEdit::Quality(value) => settings.quality = value,
        QuickEdit::Scale(value) => settings.scale = value,
        QuickEdit::Peak(value) => settings.peak = value,
        QuickEdit::NrTone(value) => settings.nr_tone = value,
        QuickEdit::NrStructure(value) => settings.nr_structure = value,
        QuickEdit::NrSkin(value) => settings.nr_skin = value,
        QuickEdit::NrPasses(value) => settings.nr_passes = value,
        QuickEdit::NrAutoMask(on) => settings.nr_auto_mask = on,
        QuickEdit::NrUiCorrection(on) => settings.nr_ui_correction = on,
        QuickEdit::Streamer(on) => settings.streamer = on,
    }
    prefs.settings = settings.validated()?;
    if settings.multiplier != 1 {
        prefs.last_multiplier = settings.multiplier;
    }
    state.capture.configure(state.effective(prefs.settings), prefs.sound);
    let warning = state.save(&prefs).err();
    let updated = prefs.clone();
    drop(prefs);
    sync_preferences(&app, window.label(), &updated);
    Ok((updated, warning))
}

#[tauri::command]
async fn change_hotkey(
    hotkey: String,
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Application>,
) -> Result<Option<String>, String> {
    if hotkey.len() > 64 || !hotkey.contains('+') {
        return Err("Добавьте Shift, Ctrl или Alt.".into());
    }
    let next: Shortcut = hotkey
        .parse()
        .map_err(|_| "Эта клавиша не поддерживается.")?;
    let _change = state.shortcut_changes.lock().await;
    let previous = *state.shortcut.lock().unwrap();
    if previous != Some(next) {
        app.global_shortcut()
            .register(next)
            .map_err(|_| "Эта комбинация занята. Попробуйте другую.")?;
        if let Some(previous) = previous
            && let Err(error) = app.global_shortcut().unregister(previous)
        {
            let _ = app.global_shortcut().unregister(next);
            return Err(error.to_string());
        }
        *state.shortcut.lock().unwrap() = Some(next);
    }
    let mut prefs = state.prefs.lock().unwrap();
    prefs.hotkey = hotkey;
    let warning = state.save(&prefs).err();
    let updated = prefs.clone();
    drop(prefs);
    sync_preferences(&app, window.label(), &updated);
    Ok(warning)
}

#[tauri::command]
fn feedback(cue: sound::Cue, variant: Option<u8>, state: State<'_, Application>) -> bool {
    let enabled = state.prefs.lock().unwrap().sound;
    cue.play_variant(enabled, variant.unwrap_or(0))
}

#[tauri::command]
fn open_log(state: State<'_, Application>) -> Result<(), String> {
    let path = state
        .capture
        .status()
        .log
        .filter(|path| path.is_file())
        .ok_or("Журнал появится после запуска движка.")?;
    Command::new("notepad.exe")
        .arg(path)
        .spawn()
        .map_err(|error| error.to_string())?;
    Ok(())
}

struct Instance(HANDLE);
// Owns a kernel handle that may be waited on and closed by another thread.
unsafe impl Send for Instance {}
impl Instance {
    fn acquire() -> Option<Self> {
        unsafe {
            let handle = CreateMutexW(None, false, w!("Local\\Veyra.Desktop.Capture")).ok()?;
            let instance = Self(handle);
            (GetLastError() != ERROR_ALREADY_EXISTS).then_some(instance)
        }
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn show_reopened(app: &AppHandle) {
    let state = app.state::<Application>();
    if !state.main_ready.load(Ordering::Acquire) {
        state.reopen_pending.store(true, Ordering::Release);
        return;
    }
    let compact_owner = state.tuning.lock().unwrap().is_some_and(|test| test.compact);
    if compact_owner {
        if show_compact(app, true) {
            play_panel_transition(app, sound::Cue::Reopen);
        }
    } else if show_main_window(app).is_ok() {
        play_panel_transition(app, sound::Cue::Reopen);
        let _ = app.emit_to("main", "panevanta-reopened", ());
    }
}

fn main() {
    if std::env::args_os().nth(1).is_some_and(|a|a=="--export-worker"){return export::worker();}
    let reopen = unsafe { CreateEventW(None, false, false, w!("Local\\Panevanta.Reopen")) }
        .ok()
        .map(Instance);
    let Some(_instance) = Instance::acquire() else {
        if let Some(event) = &reopen {
            let _ = unsafe { SetEvent(event.0) };
        }
        return;
    };
    let program = std::env::current_exe()
        .expect("RTX Screen Enhancer executable")
        .parent()
        .unwrap()
        .to_owned();
    desktop::configure_webview(&program);
    let prefs = load_preferences(&program);
    let preferred_shortcut = prefs.hotkey.clone();
    let capture = Controller::new(program.clone(), prefs.sound);
    let app = tauri::Builder::default()
        .manage(Application {
            capture,
            program,
            prefs: Mutex::new(prefs),
            source: Mutex::new(Selection::default()),
            shortcut: Mutex::new(None),
            shortcut_changes: tauri::async_runtime::Mutex::new(()),
            tuning: Mutex::new(None),
            nr_available: std::sync::OnceLock::new(),
            compact_expanded: AtomicBool::new(false),
            compact_placed: AtomicBool::new(false),
            peak_editor: AtomicU8::new(0),
            capture_windows: AtomicBool::new(false),
            restore_after_stop: AtomicBool::new(false),
            main_ready: AtomicBool::new(false),
            shortcut_warning: AtomicBool::new(false),
            reopen_pending: AtomicBool::new(false),
            tray_ready: AtomicBool::new(false),
            tray_anchor: Mutex::new(None),
        })
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state != ShortcutState::Pressed {
                        return;
                    }
                    let state = app.state::<Application>();
                    if *state.shortcut.lock().unwrap() != Some(*shortcut) {
                        return;
                    }
                    if let Err(message) = toggle_session(app, &state, false, None) {
                        let enabled = state.prefs.lock().unwrap().sound;
                        sound::Cue::Error.play(enabled);
                        let _ = app.emit("panevanta-error", message);
                    }
                })
                .build(),
        )
        .setup(move |app| {
            win::remember_foreground();
            let window_config = &app.config().app.windows[0];
            // Settings travel with the application. Chromium profiles stay in local app data.
            unsafe {let _=windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(w!("Panevanta.RTXVideo.Desktop")); }
            let main_on_top = app.state::<Application>().prefs.lock().unwrap().main_on_top;
            let window = WebviewWindowBuilder::from_config(app, window_config)?
                .transparent(true)
                .background_color(tauri::window::Color(0, 0, 0, 0))
                .always_on_top(main_on_top)
                .visible(false)
                .build()?;
            disable_browser_context_menu(&window)?;
            taskbar::install(HWND(window.hwnd()?.0));
            win::guard_panel(HWND(window.hwnd()?.0));
            let compact =
                WebviewWindowBuilder::new(app, COMPACT, WebviewUrl::App("index.html".into()))
                    .title("RTX Screen Enhancer — Быстрые настройки")
                    .inner_size(352., 414.)
                    .resizable(false)
                    .decorations(false)
                    .shadow(false)
                    .transparent(true)
                    .skip_taskbar(true)
                    .always_on_top(true)
                    .focused(false)
                    .focusable(false)
                    .visible(false)
                    .build()?;
            disable_browser_context_menu(&compact)?;
            if let Err(error) = win::guard_compact(HWND(compact.hwnd()?.0)) {
                eprintln!("Panevanta compact window: {error}");
                let _ = compact.destroy();
            }
            let tray_panel =
                WebviewWindowBuilder::new(app, TRAY_PANEL, WebviewUrl::App("index.html".into()))
                    .title("RTX Screen Enhancer — Системный трей")
                    .inner_size(320., 404.)
                    .decorations(false)
                    .transparent(true)
                    .resizable(false)
                    .shadow(false)
                    .always_on_top(true)
                    .skip_taskbar(true)
                    .focused(false)
                    .visible(false)
                    .build()?;
            disable_browser_context_menu(&tray_panel)?;
            install_tray(app)?;
            watch_capture_windows(app.handle().clone());
            #[cfg(feature = "window-smoke")]
            window_smoke::start(app.handle().clone());
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<Application>();
                let _change = state.shortcut_changes.lock().await;
                if state.shortcut.lock().unwrap().is_some() {
                    return;
                }
                if let Ok(shortcut) = preferred_shortcut.parse::<Shortcut>() {
                    if handle.global_shortcut().register(shortcut).is_ok() {
                        *state.shortcut.lock().unwrap() = Some(shortcut);
                    } else {
                        state.shortcut_warning.store(true, Ordering::SeqCst);
                        notify_shortcut_warning(&handle, &state);
                    }
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label()=="main" && let WindowEvent::DragDrop(tauri::DragDropEvent::Drop{paths,..})=event {
                let _=window.emit_to("main","panevanta-export-files",paths);
            }
            if matches!(event, WindowEvent::Focused(false)) && window.label() != TRAY_PANEL
                && let Some(panel) = window.app_handle().get_webview_window(window.label())
                && !panel.is_focused().unwrap_or(true)
            {
                end_peak_input(&panel);
            }
            if window.label() == TRAY_PANEL
                && matches!(event, WindowEvent::Focused(false))
                && !window.is_focused().unwrap_or(true)
                && window.hide().is_ok()
            {
                let _ = window.app_handle().emit_to(TRAY_PANEL, PANEL_VISIBILITY, false);
            }
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.label()=="main" && export::busy(){
                api.prevent_close();
                let _=window.app_handle().emit_to("main","export-close-request",());
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.app_handle().tray_by_id(TRAY_ID).is_some()
            {
                if window.label() == TRAY_PANEL {
                    api.prevent_close();
                    window.state::<Application>().tray_anchor.lock().unwrap().take();
                    if window.hide().is_ok() {
                        let _ = window.app_handle().emit_to(TRAY_PANEL, PANEL_VISIBILITY, false);
                    }
                    play_panel_transition(window.app_handle(), sound::Cue::TrayDismiss);
                    return;
                }
                if let Some(window) = window.app_handle().get_webview_window(window.label())
                    && (window.label() == COMPACT || window.label() == "main")
                    && (cancel_owned_tuning(&window) || hide_panel_window(&window))
                {
                    api.prevent_close();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            desktop::open_boosty,palette_icon,export::export_adapter,export::export_measure, export::export_status,export::export_pick,export::export_start,export::export_cancel,export::export_resume,export::export_pause,export::export_exit,export::export_discard,export::export_cleanup,export::export_reveal,
            sources,
            select_source,
            preferences,
            nr_available,
            status,
            status_summary,
            panel_visible,
            toggle,
            stop,
            show_full_settings,
            show_compact_panel,
            drag_compact,
            panel_ready,
            compact_expanded,
            peak_input,
            apply_tuning,
            compact_details,
            hide_compact,
            tray_ready,
            present_tray,
            tray_action,
            sync_panel_focus,
            begin_tuning,
            test_profile,
            end_tuning,
            update_preferences,
            update_quick,
            change_hotkey,
            feedback,
            open_log
        ])
        .build(tauri::generate_context!());
    let app = match app {
        Ok(app) => app,
        Err(error) => {
            let message =
                windows::core::HSTRING::from(format!("Не удалось открыть RTX Screen Enhancer.\n\n{error}"));
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                    None,
                    &message,
                    w!("RTX Screen Enhancer"),
                    windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
                );
            }
            return;
        }
    };
    if let Some(reopen) = reopen {
        let app = app.handle().clone();
        std::thread::spawn(move || {
            let event = reopen;
            while unsafe { WaitForSingleObject(event.0, INFINITE) }.0 == 0 {
                let handle = app.clone();
                if app.run_on_main_thread(move || show_reopened(&handle)).is_err() {
                    break;
                }
            }
        });
    }
    app.run(|app, event| {
        if matches!(event, RunEvent::Exit) {
            let state = app.state::<Application>();
            state.capture.shutdown();
        }
    });
}
