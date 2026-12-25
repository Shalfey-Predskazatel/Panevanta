use serde::Serialize;
use std::{
    mem::size_of,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use windows::{
    Win32::{
        Devices::Display::*,
        Foundation::*,
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput6},
            Gdi::*,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Performance::*,
            Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RegGetValueW},
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, Interface, PCWSTR, PWSTR, Result, w},
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SourceId {
    pub handle: usize,
    pub screen: bool,
}

use serde::Deserialize;

#[derive(Serialize)]
pub struct Source {
    pub id: SourceId,
    pub label: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SavedSource {
    label: String,
    device: Option<String>,
    executable: Option<String>,
    class: Option<String>,
}

impl SavedSource {
    pub fn from_id(id: SourceId) -> Option<Self> {
        if id.screen {
            let monitor = monitor_info(id.monitor())?;
            return Some(Self {
                label: String::new(),
                device: Some(String::from_utf16_lossy(wide_name(&monitor.szDevice))),
                executable: None,
                class: None,
            });
        }
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(id.window(), Some(&mut pid));
            if pid == 0 || pid == std::process::id() {
                return None;
            }
            let mut title = [0u16; 512];
            let count = GetWindowTextW(id.window(), &mut title);
            if count <= 0 {
                return None;
            }
            let mut class = [0u16; 256];
            let class_length = GetClassNameW(id.window(), &mut class);
            let executable = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
                .ok()
                .and_then(|process| {
                    let mut path = vec![0u16; 32768];
                    let mut length = path.len() as u32;
                    let status = QueryFullProcessImageNameW(
                        process,
                        PROCESS_NAME_WIN32,
                        PWSTR(path.as_mut_ptr()),
                        &mut length,
                    );
                    let _ = CloseHandle(process);
                    status
                        .ok()
                        .map(|_| String::from_utf16_lossy(&path[..length as usize]).to_lowercase())
                });
            Some(Self {
                label: String::from_utf16_lossy(&title[..count as usize]),
                device: None,
                executable,
                class: (class_length > 0)
                    .then(|| String::from_utf16_lossy(&class[..class_length as usize])),
            })
        }
    }

    pub fn find(&self, sources: &[Source]) -> Option<SourceId> {
        let mut matches = Vec::new();
        for source in sources
            .iter()
            .filter(|item| item.id.screen == self.device.is_some())
        {
            let Some(candidate) = Self::from_id(source.id) else {
                continue;
            };
            if let Some(device) = &self.device {
                if candidate.device.as_ref() == Some(device) {
                    return Some(source.id);
                }
            } else if self
                .executable
                .as_ref()
                .is_none_or(|value| candidate.executable.as_ref() == Some(value))
                && self
                    .class
                    .as_ref()
                    .is_none_or(|value| candidate.class.as_ref() == Some(value))
            {
                matches.push((source.id, candidate.label == self.label));
            }
        }
        let mut exact = matches.iter().filter(|(_, exact)| *exact);
        if let Some((id, _)) = exact.next() {
            return exact.next().is_none().then_some(*id);
        }
        (self.executable.is_some() && matches.len() == 1).then(|| matches[0].0)
    }
}

impl SourceId {
    pub fn work_area(self) -> Option<RECT> {
        Some(monitor_info(self.monitor())?.monitorInfo.rcWork)
    }

    pub fn monitor_size(self) -> Option<(i32, i32)> {
        let rect = monitor_info(self.monitor())?.monitorInfo.rcMonitor;
        Some((rect.right - rect.left, rect.bottom - rect.top))
    }

    pub fn window(self) -> HWND {
        HWND(self.handle as _)
    }

    pub fn monitor(self) -> HMONITOR {
        if self.screen {
            HMONITOR(self.handle as _)
        } else {
            unsafe { MonitorFromWindow(self.window(), MONITOR_DEFAULTTONEAREST) }
        }
    }

    pub fn bounds(self) -> Option<RECT> {
        if self.screen {
            return Some(monitor_info(self.monitor())?.monitorInfo.rcMonitor);
        }
        let mut rect = RECT::default();
        unsafe {
            DwmGetWindowAttribute(
                self.window(),
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut rect as *mut RECT).cast(),
                size_of::<RECT>() as u32,
            )
            .ok()?;
        }
        (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
    }

    pub fn can_show(self, _panel: usize) -> bool {
        if self.screen {
            return true;
        }
        unsafe {
            let source = self.window();
            if IsIconic(source).as_bool() || !IsWindowVisible(source).as_bool() {
                return false;
            }
            let foreground = GetForegroundWindow();
            if foreground == source {
                return true;
            }
            let id = foreground.0 as usize;
            if id == 0 || (id != MAIN_HWND.load(Ordering::Acquire)
                && id != COMPACT_HWND.load(Ordering::Acquire))
            {
                return false;
            }
            // A keyboard edit in the controller must not reveal the source
            // through another application that now covers it.
            let mut bounds = RECT::default();
            if GetWindowRect(source, &mut bounds).is_err() || cloaked(source) {
                return false;
            }
            source_directly_below(self.handle, below_windows(id, next_window), |other| {
                covers_source(HWND(other as _), bounds)
            })
        }
    }

    pub fn return_focus_from(self, panel: usize) {
        unsafe {
            if GetForegroundWindow().0 as usize != panel {
                return;
            }
            let target = if self.screen {
                let previous = HWND(PREVIOUS_FOREGROUND.load(Ordering::Relaxed) as _);
                if !external_window(previous)
                    || MonitorFromWindow(previous, MONITOR_DEFAULTTONULL) != self.monitor()
                {
                    return;
                }
                previous
            } else {
                self.window()
            };
            if external_window(target) {
                let _ = SetForegroundWindow(target);
            }
        }
    }
}

static MAIN_VISIBLE: AtomicBool = AtomicBool::new(false);
static NATIVE_PANEL_GUARD: AtomicBool = AtomicBool::new(false);
static PREVIOUS_FOREGROUND: AtomicUsize = AtomicUsize::new(0);
// The renderer can outlive a switch between the three controller windows.
// Keep an explicit allowlist: the preview and RTX output are in this process too.
static MAIN_HWND: AtomicUsize = AtomicUsize::new(0);
static COMPACT_HWND: AtomicUsize = AtomicUsize::new(0);
static TRAY_HWND: AtomicUsize = AtomicUsize::new(0);
const RESTORE_FOREGROUND: u32 = WM_APP + 23;

pub fn allow_main_visible(visible: bool) {
    MAIN_VISIBLE.store(visible, Ordering::Release);
}

pub fn guard_panel(hwnd: HWND) -> bool {

    MAIN_HWND.store(hwnd.0 as usize, Ordering::Release);
    unsafe { SetWindowSubclass(hwnd, Some(panel_proc), 1, 0).as_bool() }
}

const COMPACT_GUARD: usize = 2;
static COMPACT_BLOCKED: AtomicBool = AtomicBool::new(true);
static COMPACT_DRAG: std::sync::Mutex<Option<(f64, f64)>> = std::sync::Mutex::new(None);
static COMPACT_ANCHOR: std::sync::Mutex<Option<CompactAnchor>> = std::sync::Mutex::new(None);

pub fn guard_compact(hwnd: HWND) -> Result<()> {
    unsafe {
        if !SetWindowSubclass(hwnd, Some(compact_proc), COMPACT_GUARD, 0).as_bool() {
            return Err(windows::core::Error::from_win32());
        }
        COMPACT_BLOCKED.store(true, Ordering::Release);
        let old = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(
            hwnd,
            GWL_EXSTYLE,
            (old & !(WS_EX_APPWINDOW.0 as isize))
                | (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE).0 as isize,
        );
        SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)?;
        COMPACT_HWND.store(hwnd.0 as usize, Ordering::Release);
        Ok(())
    }
}

pub fn block_compact_activation(hwnd: HWND, blocked: bool) {
    let was_blocked = COMPACT_BLOCKED.swap(blocked, Ordering::AcqRel);
    unsafe {
        let old = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let flag = WS_EX_NOACTIVATE.0 as isize;
        let tool = (old & !(WS_EX_APPWINDOW.0 as isize)) | WS_EX_TOOLWINDOW.0 as isize;
        let style = if blocked { tool | flag } else { tool & !flag };
        if style != old {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);
        }
        // A settings field may already own the keyboard when capture starts.
        // Defer restoration so a deliberate source focus change takes priority.
        if blocked && !was_blocked && GetForegroundWindow() == hwnd {
            let previous = PREVIOUS_FOREGROUND.load(Ordering::Relaxed);
            if previous != 0 {
                let _ = PostMessageW(Some(hwnd), RESTORE_FOREGROUND, WPARAM(0), LPARAM(previous as isize));
            }
        }
    }
}

pub fn show_without_activation(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

pub fn raise_main_window(hwnd: HWND, always_on_top: bool) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(if always_on_top { HWND_TOPMOST } else { HWND_TOP }),
            0, 0, 0, 0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        let _ = SetForegroundWindow(hwnd);
    }
}

// Store only the part of the expansion which had to grow left/up to fit.
// Fractions follow a drag and stay valid if the display scale changes.
#[derive(Clone, Copy, Default)]
struct CompactAnchor {
    x: f64,
    y: f64,
}

fn compact_geometry(
    rect: RECT,
    area: RECT,
    scale: f64,
    expanded: bool,
    anchor: Option<CompactAnchor>,
) -> (RECT, Option<CompactAnchor>) {
    let (width, height) = if expanded { (600., 720.) } else { (352., 414.) };
    let width = ((width * scale).round() as i32).clamp(1, (area.right - area.left).max(1));
    let height = ((height * scale).round() as i32).clamp(1, (area.bottom - area.top).max(1));
    let dx = width - (rect.right - rect.left);
    let dy = height - (rect.bottom - rect.top);
    let pivot = anchor.unwrap_or_default();
    let left = (rect.left - (pivot.x * f64::from(dx)).round() as i32)
        .clamp(area.left, (area.right - width).max(area.left));
    let top = (rect.top - (pivot.y * f64::from(dy)).round() as i32)
        .clamp(area.top, (area.bottom - height).max(area.top));
    let next = RECT { left, top, right: left + width, bottom: top + height };
    let anchor = expanded.then(|| {
        anchor.unwrap_or_else(|| {
            let fraction = |shift: i32, growth: i32| {
                (f64::from(shift) / f64::from(growth.max(1))).clamp(0., 1.)
            };
            CompactAnchor { x: fraction(rect.left - left, dx), y: fraction(rect.top - top, dy) }
        })
    });
    (next, anchor)
}

pub fn resize_compact(hwnd: HWND, scale: f64, expanded: bool) -> Result<()> {
    unsafe {
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect)?;
        let info = monitor_info(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST))
            .ok_or_else(windows::core::Error::from_win32)?;
        let current = *COMPACT_ANCHOR.lock().unwrap();
        let (next, anchor) = compact_geometry(rect, info.monitorInfo.rcWork, scale, expanded, current);
        if next != rect {
            SetWindowPos(
                hwnd,
                None,
                next.left,
                next.top,
                next.right - next.left,
                next.bottom - next.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )?;
        }
        *COMPACT_ANCHOR.lock().unwrap() = anchor;
        Ok(())
    }
}

pub fn place_compact(hwnd: HWND, source: SourceId) {
    if let Some(area) = source.work_area() {
        unsafe {
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_ok() {
                let x = (area.right - (rect.right - rect.left) - 20).max(area.left);
                let y = area.top + 20;
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }
}

pub fn drag_compact(hwnd: HWND, action: &str) -> Result<()> {
    drag_compact_with_cursor(hwnd, action, || {
        let mut point = POINT::default();
        unsafe { GetCursorPos(&mut point)?; }
        Ok(point)
    })
}

fn compact_drag_position(grip: (f64, f64), point: POINT, rect: RECT, area: RECT) -> POINT {
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    let x = point.x - (grip.0 * f64::from(width)).round() as i32;
    let y = point.y - (grip.1 * f64::from(height)).round() as i32;
    POINT {
        x: x.clamp(area.left, (area.right - width).max(area.left)),
        y: y.clamp(area.top, (area.bottom - height).max(area.top)),
    }
}

fn drag_compact_with_cursor(hwnd: HWND, action: &str, cursor: impl FnOnce() -> Result<POINT>) -> Result<()> {
    unsafe {
        if action == "end" {
            *COMPACT_DRAG.lock().unwrap() = None;
            return Ok(());
        }
        let drag = if matches!(action, "finish" | "begin") {
            COMPACT_DRAG.lock().unwrap().take()
        } else {
            *COMPACT_DRAG.lock().unwrap()
        };
        if drag.is_none() && action != "begin" {
            return Ok(());
        }
        let point = cursor()?;
        if action == "begin" {
            let mut rect = RECT::default();
            GetWindowRect(hwnd, &mut rect)?;
            // A monitor change can resize the panel while the pointer is down.
            *COMPACT_DRAG.lock().unwrap() = Some((
                f64::from(point.x - rect.left) / f64::from((rect.right - rect.left).max(1)),
                f64::from(point.y - rect.top) / f64::from((rect.bottom - rect.top).max(1)),
            ));
        } else if let Some(grip) = drag
            && let Some(info) = monitor_info(MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST))
        {
            // Recheck at release if the final move itself triggered WM_DPICHANGED.
            let passes = if action == "finish" { 2 } else { 1 };
            for _ in 0..passes {
                let mut rect = RECT::default();
                GetWindowRect(hwnd, &mut rect)?;
                let dest = compact_drag_position(grip, point, rect, info.monitorInfo.rcWork);
                if (rect.left, rect.top) == (dest.x, dest.y) {
                    break;
                }
                SetWindowPos(hwnd, None, dest.x, dest.y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod compact_tests {
    use super::{POINT, RECT, compact_drag_position, compact_geometry};

    fn rect(left: i32, top: i32, width: i32, height: i32) -> RECT {
        RECT { left, top, right: left + width, bottom: top + height }
    }

    #[test]
    fn repeated_expand_and_collapse_restore_the_exact_position() {
        for area in [rect(-1920, -70, 1920, 1040), rect(48, 80, 740, 670)] {
            for scale in [1.0_f64, 1.25, 1.5, 1.75, 2.] {
                let width = ((352. * scale).round() as i32).min(area.right - area.left);
                let height = ((414. * scale).round() as i32).min(area.bottom - area.top);
                for gap in [0, 20, 100, 520, 2000] {
                    let small = rect(
                        (area.right - width - gap).max(area.left),
                        (area.bottom - height - gap).max(area.top),
                        width,
                        height,
                    );
                    let (large, anchor) = compact_geometry(small, area, scale, true, None);
                    assert!(large.left >= area.left && large.top >= area.top);
                    assert!(large.right <= area.right && large.bottom <= area.bottom);
                    let (same, anchor) = compact_geometry(large, area, scale, true, anchor);
                    assert_eq!(same, large);
                    let (restored, anchor) = compact_geometry(same, area, scale, false, anchor);
                    assert_eq!(restored, small);
                    assert!(anchor.is_none());
                }
            }
        }
    }

    #[test]
    fn collapse_follows_drag_and_dpi_without_returning_to_the_old_monitor() {
        let area = rect(0, 0, 1920, 1080);
        let small = rect(1568, 666, 352, 414);
        let (_, anchor) = compact_geometry(small, area, 1., true, None);
        let moved = rect(1200, 300, 600, 720);
        let (restored, _) = compact_geometry(moved, area, 1., false, anchor);
        assert_eq!(restored, rect(1448, 606, 352, 414));

        let second = rect(-2560, -400, 2560, 1440);
        let moved = rect(-1150, -100, 900, 1080);
        let (restored, _) = compact_geometry(moved, second, 1.5, false, anchor);
        assert_eq!(restored, rect(-778, 359, 528, 621));
        let reduced = rect(-2560, -400, 2320, 1200);
        let (restored, _) = compact_geometry(moved, reduced, 1.5, false, anchor);
        assert_eq!(restored, rect(-778, 179, 528, 621));
    }

    #[test]
    fn drag_preserves_the_grip_and_uses_the_current_dpi_at_the_edge() {
        let area = rect(-2560, -400, 2560, 1440);
        let grip = (0.25, 0.025);
        let pointer = POINT { x: -1100, y: 30 };
        let normal = compact_drag_position(grip, pointer, rect(0, 0, 600, 720), area);
        assert_eq!((normal.x, normal.y), (-1250, 12));
        let scaled = rect(0, 0, 900, 1080);
        let large = compact_drag_position(grip, POINT { x: -1100, y: -100 }, scaled, area);
        assert_eq!((large.x, large.y), (-1325, -127));
        let edge = compact_drag_position(grip, POINT { x: -1, y: 1039 }, scaled, area);
        assert_eq!((edge.x, edge.y), (-900, -40));
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires an interactive Windows desktop"]
fn live_compact_window_drag() -> Result<()> {
    unsafe {
        let area = monitor_info(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY))
            .unwrap().monitorInfo.rcWork;
        let x = area.left + 64;
        let y = area.top + 64;
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"),
            w!("Panevanta QA"), WS_POPUP, x, y, 240, 140, None, None, None, None)?;
        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) { unsafe { let _ = DestroyWindow(self.0); } }
        }
        let _window = Window(hwnd);
        let mouse = || SendMessageW(hwnd, WM_MOUSEACTIVATE, Some(WPARAM(hwnd.0 as usize)),
            Some(LPARAM(((WM_LBUTTONDOWN << 16) | HTCLIENT) as isize)));
        let default_response = mouse();
        guard_compact(hwnd)?;
        let no_activate = || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_NOACTIVATE.0 as isize != 0;
        assert!(no_activate());
        assert_eq!(mouse().0, MA_NOACTIVATE as isize);
        assert_eq!(SendMessageW(hwnd, WM_POINTERACTIVATE, None, None).0, PA_NOACTIVATE as isize);
        block_compact_activation(hwnd, false);
        assert!(!no_activate());
        assert_eq!(mouse(), default_response);
        block_compact_activation(hwnd, true);
        assert!(no_activate());
        assert_eq!(mouse().0, MA_NOACTIVATE as isize);
        let position = || {
            let mut rect = RECT::default();
            GetWindowRect(hwnd, &mut rect).unwrap();
            (rect.left, rect.top)
        };
        let step = |action, dx, dy| drag_compact_with_cursor(hwnd, action,
            || Ok(POINT { x: x + 20 + dx, y: y + 10 + dy }));
        assert_eq!(position(), (x, y));
        step("begin", 0, 0)?;
        for n in 1..=100 {
            step("move", n, n/2)?;
            assert_eq!(position(), (x+n, y+n/2));
        }
        step("finish", 125, 65)?;
        assert_eq!(position(), (x+125, y+65));
        step("move", 0, 0)?;
        assert_eq!(position(), (x+125, y+65));
        step("begin", 125, 65)?;
        step("move", -84, -74)?;
        assert_eq!(position(), (area.left, area.top));
        step("end", 0, 0)?;
        step("finish", 200, 200)?;
        assert_eq!(position(), (area.left, area.top));
        resize_compact(hwnd, 1., false)?;
        let right = (area.right - 372).max(area.left);
        let bottom = (area.bottom - 434).max(area.top);
        SetWindowPos(hwnd, None, right, bottom, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)?;
        for _ in 0..5 {
            resize_compact(hwnd, 1., true)?;
            resize_compact(hwnd, 1., false)?;
            assert_eq!(position(), (right, bottom));
        }
        assert_ne!(GetForegroundWindow(), hwnd);
        println!("Focus guard, 100 moves, cancellation and five resize cycles verified on HWND {hwnd:?}");
        Ok(())
    }
}

unsafe extern "system" fn compact_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    let blocked = COMPACT_BLOCKED.load(Ordering::Acquire);
    unsafe {
        match msg {
            WM_MOUSEACTIVATE if blocked => return LRESULT(MA_NOACTIVATE as isize),
            WM_POINTERACTIVATE if blocked => return LRESULT(PA_NOACTIVATE as isize),
            WM_ACTIVATE if wparam.0 & 0xffff != WA_INACTIVE as usize => {
                let previous = HWND(lparam.0 as _);
                if external_window(previous) {
                    PREVIOUS_FOREGROUND.store(previous.0 as usize, Ordering::Relaxed);
                    if blocked {
                        let _ = PostMessageW(Some(hwnd), RESTORE_FOREGROUND, WPARAM(0), lparam);
                    }
                }
            }
            RESTORE_FOREGROUND => {
                let previous = HWND(lparam.0 as _);
                if blocked && GetForegroundWindow() == hwnd && external_window(previous) {
                    let _ = SetForegroundWindow(previous);
                }
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                COMPACT_HWND.store(0, Ordering::Release);
                *COMPACT_DRAG.lock().unwrap() = None;
                *COMPACT_ANCHOR.lock().unwrap() = None;
                let _ = RemoveWindowSubclass(hwnd, Some(compact_proc), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

pub fn remember_foreground() {
    let hwnd = unsafe { GetForegroundWindow() };
    if external_window(hwnd) {
        PREVIOUS_FOREGROUND.store(hwnd.0 as usize, Ordering::Relaxed);
    }
}

pub fn block_panel_activation(blocked: bool) {
    NATIVE_PANEL_GUARD.store(blocked, Ordering::Relaxed);
}

fn external_window(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool()
            || IsIconic(hwnd).as_bool()
            || !IsWindowVisible(hwnd).as_bool()
        {
            return false;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut class = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut class) as usize;
        pid != 0
            && pid != std::process::id()
            && !matches!(
                String::from_utf16_lossy(&class[..len]).as_str(),
                "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW"
            )
    }
}

unsafe extern "system" fn panel_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    let blocked = NATIVE_PANEL_GUARD.load(Ordering::Relaxed);
    unsafe {
        match msg {
            
            WM_WINDOWPOSCHANGING if !MAIN_VISIBLE.load(Ordering::Acquire) => {
                let pos = &mut *(lparam.0 as *mut WINDOWPOS);
                pos.flags = (pos.flags & !SWP_SHOWWINDOW) | SWP_HIDEWINDOW | SWP_NOACTIVATE;
            }
            WM_MOUSEACTIVATE if blocked => return LRESULT(MA_NOACTIVATE as isize),
            WM_POINTERACTIVATE if blocked => return LRESULT(PA_NOACTIVATE as isize),
            WM_ACTIVATE if wparam.0 & 0xffff != WA_INACTIVE as usize => {
                let previous = HWND(lparam.0 as _);
                if external_window(previous) {
                    PREVIOUS_FOREGROUND.store(previous.0 as usize, Ordering::Relaxed);
                    if blocked {
                        let _ = PostMessageW(Some(hwnd), RESTORE_FOREGROUND, WPARAM(0), lparam);
                    }
                }
            }
            RESTORE_FOREGROUND => {
                let previous = HWND(lparam.0 as _);
                if blocked && GetForegroundWindow() == hwnd && external_window(previous) {
                    let _ = SetForegroundWindow(previous);
                }
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                MAIN_HWND.store(0, Ordering::Release);
                let _ = RemoveWindowSubclass(hwnd, Some(panel_proc), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

fn monitor_info(handle: HMONITOR) -> Option<MONITORINFOEXW> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    unsafe {
        GetMonitorInfoW(handle, &mut info.monitorInfo)
            .as_bool()
            .then_some(info)
    }
}

pub fn list_sources() -> Vec<Source> {
    unsafe extern "system" fn monitor_callback(
        handle: HMONITOR,
        _: HDC,
        _: *mut RECT,
        state: LPARAM,
    ) -> BOOL {
        let sources = unsafe { &mut *(state.0 as *mut Vec<Source>) };
        if let Some(info) = monitor_info(handle) {
            let bounds = info.monitorInfo.rcMonitor;
            sources.push(Source {
                id: SourceId {
                    handle: handle.0 as usize,
                    screen: true,
                },
                label: format!(
                    "Экран {} · {} × {}",
                    sources.len() + 1,
                    bounds.right - bounds.left,
                    bounds.bottom - bounds.top
                ),
            });
        }
        BOOL(1)
    }
    unsafe extern "system" fn window_callback(handle: HWND, state: LPARAM) -> BOOL {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(handle, Some(&mut pid));
            if pid == std::process::id()
                || !IsWindowVisible(handle).as_bool()
                || IsIconic(handle).as_bool()
                || cloaked(handle)
            {
                return BOOL(1);
            }
            let id = SourceId {
                handle: handle.0 as usize,
                screen: false,
            };
            let mut title = [0u16; 512];
            let count = GetWindowTextW(handle, &mut title);
            if count > 0 && id.bounds().is_some() {
                let sources = &mut *(state.0 as *mut Vec<Source>);
                sources.push(Source {
                    id,
                    label: String::from_utf16_lossy(&title[..count as usize]),
                });
            }
        }
        BOOL(1)
    }

    let mut sources = Vec::new();
    let data = LPARAM((&mut sources as *mut Vec<Source>) as isize);
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(monitor_callback), data);
        let _ = EnumWindows(Some(window_callback), data);
    }
    sources
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    pub hz: f64,
    pub white: f32,
    pub hdr: bool,
    pub peak_nits: Option<i32>,
}

impl Display {
    pub fn hdr_peak(self, requested: i32) -> Option<i32> {
        let display_peak = self.peak_nits.unwrap_or(400);
        self.hdr.then_some(if requested > 0 {
            requested
        } else {
            display_peak
        })
    }
}

pub fn display(source: SourceId) -> Display {
    query_display(source).unwrap_or(Display {
        hz: 60.,
        white: 1.,
        hdr: false,
        peak_nits: None,
    })
}

pub fn query_display(source: SourceId) -> Option<Display> {
    let monitor_handle = source.monitor();
    let monitor = monitor_info(monitor_handle)?;
    let paths = active_display_paths()?;
    unsafe {
        for path in paths {
            let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut name.header) != 0
                || wide_name(&name.viewGdiDeviceName) != wide_name(&monitor.szDevice)
            {
                continue;
            }
            let target = path.targetInfo;
            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    size: size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                    adapterId: target.adapterId,
                    id: target.id,
                },
                SDRWhiteLevel: 1000,
            };
            let _ = DisplayConfigGetDeviceInfo(&mut white.header);

            // GET_ADVANCED_COLOR_INFO_2 is available on newer versions of Windows 11.
            #[repr(C)]
            struct AdvancedColor2 {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
                flags: u32,
                encoding: u32,
                bits_per_channel: u32,
                active_color_mode: u32,
            }
            let mut color = AdvancedColor2 {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(15),
                    size: size_of::<AdvancedColor2>() as u32,
                    ..white.header
                },
                flags: 0,
                encoding: 0,
                bits_per_channel: 0,
                active_color_mode: 0,
            };
            let hdr = if DisplayConfigGetDeviceInfo(&mut color.header) == 0 {
                color.active_color_mode == 2
            } else {
                let mut legacy = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
                    header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                        r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                        size: size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
                        ..white.header
                    },
                    ..Default::default()
                };
                DisplayConfigGetDeviceInfo(&mut legacy.header) == 0
                    && legacy.Anonymous.value & 2 != 0
            };
            let hz = target.refreshRate.Numerator as f64 / target.refreshRate.Denominator as f64;
            return Some(Display {
                hz: if (24. ..=1000.).contains(&hz) {
                    hz
                } else {
                    60.
                },
                white: if hdr {
                    (white.SDRWhiteLevel as f32 / 1000.).clamp(1., 6.)
                } else {
                    1.
                },
                hdr,
                peak_nits: if hdr {
                    panel_peak_nits(target).or_else(|| display_peak_nits(monitor_handle))
                } else {
                    None
                },
            });
        }
    }
    None
}

fn active_display_paths() -> Option<Vec<DISPLAYCONFIG_PATH_INFO>> {
    let flags = QDC_ONLY_ACTIVE_PATHS;
    let mut paths = Vec::new();
    let mut modes = Vec::new();
    for _ in 0..3 {
        let (mut path_count, mut mode_count) = (0, 0);
        unsafe {
            if GetDisplayConfigBufferSizes(flags, &mut path_count, &mut mode_count) != ERROR_SUCCESS {
                return None;
            }
            paths.resize(path_count as usize, DISPLAYCONFIG_PATH_INFO::default());
            modes.resize(mode_count as usize, DISPLAYCONFIG_MODE_INFO::default());
            match QueryDisplayConfig(flags, &mut path_count, paths.as_mut_ptr(), &mut mode_count, modes.as_mut_ptr(), None) {
                ERROR_SUCCESS => {
                    paths.truncate(path_count as usize);
                    return Some(paths);
                }
                ERROR_INSUFFICIENT_BUFFER => continue,
                _ => return None,
            }
        }
    }
    None
}

fn panel_peak_nits(target: DISPLAYCONFIG_PATH_TARGET_INFO) -> Option<i32> {
    let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: target.adapterId,
            id: target.id,
        },
        ..Default::default()
    };
    if unsafe { DisplayConfigGetDeviceInfo(&mut name.header) } != 0 {
        return None;
    }
    let path = String::from_utf16_lossy(wide_name(&name.monitorDevicePath));
    let mut parts = path.strip_prefix(r"\\?\")?.split('#');
    let bus = parts.next()?;
    let model = parts.next()?;
    let instance = parts.next()?;
    if !bus.eq_ignore_ascii_case("DISPLAY") {
        return None;
    }
    let key: Vec<u16> = format!(r"SYSTEM\CurrentControlSet\Enum\DISPLAY\{model}\{instance}\Device Parameters")
        .encode_utf16().chain([0]).collect();
    let mut edid = [0u8; 4096];
    let mut length = edid.len() as u32;
    let result = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(key.as_ptr()), w!("EDID"), RRF_RT_REG_BINARY,
            None, Some(edid.as_mut_ptr().cast()), Some(&mut length))
    };
    if result != ERROR_SUCCESS {
        return None;
    }
    edid_peak_nits(edid.get(..length as usize)?)
}

fn edid_peak_nits(edid: &[u8]) -> Option<i32> {
    fn cta_peak(mut blocks: &[u8]) -> Option<i32> {
        while let Some((&tag, rest)) = blocks.split_first() {
            let (block, next) = rest.split_at_checked(usize::from(tag & 31))?;
            if tag >> 5 == 7 && block.first() == Some(&6)
                && let Some(&level) = block.get(3).filter(|&&value| value != 0)
            {
                let nits = (50.0 * 2f64.powf(f64::from(level) / 32.0)).round() as i32;
                if (120..=10_000).contains(&nits) { return Some(nits); }
            }
            blocks = next;
        }
        None
    }
    edid.as_chunks::<128>().0.iter().skip(1).take(usize::from(*edid.get(126)?)).find_map(|extension| {
        if extension.iter().fold(0u8, |sum, value| sum.wrapping_add(*value)) != 0 {
            return None;
        }
        match extension[0] {
            2 => cta_peak(extension.get(4..usize::from(extension[2]).min(127))?),
            0x70 if extension[1] >= 0x20 => {
                let mut blocks = extension.get(5..(5 + usize::from(extension[2])).min(127))?;
                while blocks.len() >= 3 {
                    let (block, next) = blocks.split_at_checked(3 + usize::from(blocks[2]))?;
                    if block[0] == 0x81 && let Some(nits) = cta_peak(&block[3..]) {
                        return Some(nits);
                    }
                    blocks = next;
                }
                None
            }
            _ => None,
        }
    })
}

fn display_peak_nits(monitor: HMONITOR) -> Option<i32> {
    // The display can be attached to the integrated GPU while capture uses NVIDIA.
    unsafe {
        let factory = CreateDXGIFactory1::<IDXGIFactory1>().ok()?;
        for index in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(index) else {
                break;
            };
            for output in 0.. {
                let Ok(output) = adapter.EnumOutputs(output) else {
                    break;
                };
                let Some(desc) = output
                    .cast::<IDXGIOutput6>()
                    .ok()
                    .and_then(|output| output.GetDesc1().ok())
                else {
                    continue;
                };
                if desc.Monitor == monitor && desc.AttachedToDesktop.as_bool() {
                    return (120. ..=10_000.)
                        .contains(&desc.MaxLuminance)
                        .then(|| desc.MaxLuminance.round() as i32);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod display_tests {
    use super::{Display, edid_peak_nits};

    #[test]
    #[ignore = "requires an interactive desktop with a single active HDR-capable panel"]
    fn live_panel_peak() {
        let paths = super::active_display_paths().expect("display topology");
        assert_eq!(paths.len(), 1);
        let panel = super::panel_peak_nits(paths[0].targetInfo).expect("panel HDR metadata");
        let screen = super::list_sources().into_iter().find(|s| s.id.screen).unwrap();
        let display = super::query_display(screen.id).expect("active display");
        println!("Panel peak {panel} nits, active output {display:?}");
        assert_eq!(display.hdr_peak(0), display.hdr.then_some(panel));
        assert_eq!(display.hdr_peak(500), display.hdr.then_some(500));
        let simulated = Display { hdr: true, peak_nits: Some(panel), ..display };
        assert_eq!(simulated.hdr_peak(0), Some(panel));
        assert_eq!(simulated.hdr_peak(500), Some(500));
    }

    #[test]
    fn reads_hdr_peak_from_displayid_cta_block() {
        let mut edid = [0u8; 256];
        edid[126] = 1;
        let extension = &mut edid[128..];
        extension[..15].copy_from_slice(&[0x70, 0x20, 10, 0, 0, 0x81, 0, 7, 0xe6, 6, 7, 1, 107, 107, 71]);
        extension[127] = 0u8.wrapping_sub(extension.iter().fold(0u8, |sum, value| sum.wrapping_add(*value)));
        assert_eq!(edid_peak_nits(&edid), Some(508));
        edid[140] = 0;
        assert_eq!(edid_peak_nits(&edid), None);
    }

    #[test]
    fn hdr_peak_follows_the_current_display_in_auto_and_manual_modes() {
        let mut display = Display {
            hz: 60.,
            white: 1.,
            hdr: true,
            peak_nits: Some(820),
        };
        assert_eq!(display.hdr_peak(0), Some(820));
        assert_eq!(display.hdr_peak(1000), Some(1000));
        assert_eq!(display.hdr_peak(350), Some(350));
        display.peak_nits = Some(1430);
        assert_eq!(display.hdr_peak(0), Some(1430));
        assert_eq!(display.hdr_peak(750), Some(750));
        display.peak_nits = Some(280);
        assert_eq!(display.hdr_peak(0), Some(280));
        assert_eq!(display.hdr_peak(500), Some(500));
        display.peak_nits = None;
        assert_eq!(display.hdr_peak(0), Some(400));
        assert_eq!(display.hdr_peak(750), Some(750));
        display.hdr = false;
        assert_eq!(display.hdr_peak(0), None);
        assert_eq!(display.hdr_peak(250), None);
    }
}

fn wide_name(value: &[u16]) -> &[u16] {
    &value[..value.iter().position(|&c| c == 0).unwrap_or(value.len())]
}

pub fn qpc() -> i64 {
    let mut time = 0;
    unsafe {
        QueryPerformanceCounter(&mut time).expect("QueryPerformanceCounter");
    }
    time
}

pub fn frequency() -> i64 {
    static FREQUENCY: OnceLock<i64> = OnceLock::new();
    *FREQUENCY.get_or_init(|| {
        let mut hz = 0;
        unsafe {
            QueryPerformanceFrequency(&mut hz).expect("QueryPerformanceFrequency");
        }
        hz
    })
}

fn cloaked(hwnd: HWND) -> bool {
    let mut value = 0i32;
    unsafe {
        DwmGetWindowAttribute(
            hwnd, DWMWA_CLOAKED, (&mut value as *mut i32).cast(), size_of::<i32>() as u32,
        ).is_ok() && value != 0
    }
}

fn overlaps(a: RECT, b: RECT) -> bool {
    a.left.max(b.left) < a.right.min(b.right) && a.top.max(b.top) < a.bottom.min(b.bottom)
}

fn covers_source(hwnd: HWND, bounds: RECT) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return false;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id() {
            return false;
        }
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect).is_err() || (overlaps(rect, bounds) && !cloaked(hwnd))
    }
}

fn source_directly_below(
    source: usize,
    mut windows: impl Iterator<Item = usize>,
    mut covers: impl FnMut(usize) -> bool,
) -> bool {
    windows.find(|&id| id == source || covers(id)) == Some(source)
}

fn next_window(id: usize) -> Option<usize> {
    unsafe { GetWindow(HWND(id as _), GW_HWNDNEXT).ok().map(|hwnd| hwnd.0 as usize) }
}

fn below_windows(
    start: usize,
    mut next: impl FnMut(usize) -> Option<usize>,
) -> impl Iterator<Item = usize> {
    // Z-order can change while walking it. Never visit a handle twice.
    let mut seen = std::collections::HashSet::new();
    std::iter::successors(Some(start), move |id| next(*id))
        .take_while(move |id| seen.insert(*id))
        .skip(1)
}

fn visible_topmost_control(hwnd: HWND) -> bool {
    unsafe {
        if hwnd.is_invalid() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool()
            || GetAncestor(hwnd, GA_ROOT) != hwnd
            || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 == 0
        {
            return false;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid == std::process::id() && !cloaked(hwnd)
    }
}

fn lowest_control(
    controls: [usize; 3],
    next_lower: impl FnMut(usize) -> Option<usize>,
) -> Option<usize> {
    let mut active = controls.into_iter().filter(|&id| id != 0);
    let first = active.next()?;
    if active.next().is_none() {
        return Some(first);
    }
    // Only the overlap between a panel and the tray normally needs a walk.
    below_windows(first, next_lower).filter(|id| controls.contains(id)).last().or(Some(first))
}

fn show_overlay(hwnd: HWND) {
    let controls = [&MAIN_HWND, &COMPACT_HWND, &TRAY_HWND].map(|slot| {
        let id = slot.load(Ordering::Acquire);
        let panel = HWND(id as _);
        if panel != hwnd && visible_topmost_control(panel) { id } else { 0 }
    });
    unsafe {
        let target = lowest_control(controls, |id| {
            let next = next_window(id)?;
            (GetWindowLongPtrW(HWND(next as _), GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0)
                .then_some(next)
        });
        // Show and order the new surface in one operation. Only the overlay
        // moves, so opening a new pipeline never raises or activates a panel.
        if let Some(id) = target
            && SetWindowPos(
                hwnd, Some(HWND(id as _)), 0, 0, 0, 0,
                SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            ).is_ok()
        {
            return;
        }
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

#[cfg(test)]
mod overlay_order_tests {
    use super::{RECT, below_windows, lowest_control, overlaps, source_directly_below};

    #[test]
    fn only_visible_controller_handles_can_anchor_the_overlay() {
        let order = [30, 44, 10, 45, 20, 46];
        let next = |id| {
            let pos = order.iter().position(|&item| item == id)?;
            order.get(pos + 1).copied()
        };
        assert_eq!(lowest_control([10, 20, 30], next), Some(20));
        assert_eq!(lowest_control([10, 0, 30], next), Some(10));
        assert_eq!(lowest_control([0, 20, 30], next), Some(20));
        assert_eq!(lowest_control([30, 10, 20], next), Some(20));
        assert_eq!(lowest_control([10, 0, 0], |_| panic!("unnecessary walk")), Some(10));
        assert_eq!(lowest_control([0; 3], |_| panic!("unnecessary walk")), None);
    }

    #[test]
    fn keyboard_edit_never_reveals_a_covered_or_missing_source() {
        let source = RECT { left: 80, top: 80, right: 400, bottom: 240 };
        let adjacent = RECT { left: -40, top: 100, right: 80, bottom: 120 };
        let covering = RECT { right: 81, ..adjacent };
        let stack = [1, 2, 3, 4];
        assert!(source_directly_below(3, stack.into_iter(), |id| {
            id == 4 || (id == 2 && overlaps(adjacent, source))
        }));
        assert!(!source_directly_below(3, stack.into_iter(), |id| {
            id == 2 && overlaps(covering, source)
        }));
        assert!(!source_directly_below(5, stack.into_iter(), |_| false));
        let cycle = below_windows(1, |id| Some(if id == 1 { 2 } else { 1 }));
        assert!(!source_directly_below(3, cycle, |_| false));
    }
}

pub struct Overlay {
    parent: HWND,
    pub render: HWND,
    visible: bool,
    bounds: RECT,
}

impl Overlay {
    pub fn new(bounds: RECT) -> Result<Self> {
        unsafe extern "system" fn proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            match msg {
                WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
                WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(PCWSTR::null())?.0);
            static REGISTERED: OnceLock<bool> = OnceLock::new();
            let class = w!("Panevanta.Rust.Overlay");
            if !REGISTERED.get_or_init(|| {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(proc),
                    hInstance: instance,
                    lpszClassName: class,
                    ..Default::default()
                }) != 0
            }) {
                return Err(windows::core::Error::from_win32());
            }
            let width = bounds.right - bounds.left;
            let height = bounds.bottom - bounds.top;
            let parent = CreateWindowExW(
                WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TRANSPARENT
                    | WS_EX_LAYERED
                    | WS_EX_TOPMOST,
                class,
                w!(""),
                WS_POPUP | WS_DISABLED,
                bounds.left,
                bounds.top,
                width,
                height,
                None,
                None,
                Some(instance),
                None,
            )?;
            let configure = (|| {
                SetLayeredWindowAttributes(parent, COLORREF(0), 255, LWA_ALPHA)?;
                SetWindowDisplayAffinity(parent, WDA_EXCLUDEFROMCAPTURE)?;
                CreateWindowExW(
                    WS_EX_TRANSPARENT,
                    class,
                    w!(""),
                    WS_CHILD | WS_VISIBLE | WS_DISABLED,
                    0,
                    0,
                    width,
                    height,
                    Some(parent),
                    None,
                    Some(instance),
                    None,
                )
            })();
            match configure {
                Ok(render) => Ok(Self {
                    parent,
                    render,
                    visible: false,
                    bounds,
                }),
                Err(error) => {
                    let _ = DestroyWindow(parent);
                    Err(error)
                }
            }
        }
    }

    pub fn update(&mut self, show: bool, bounds: Option<RECT>, _panel: usize) {
        unsafe {
            if let Some(rect) = bounds.filter(|rect| *rect != self.bounds) {
                self.bounds = rect;
                let width = rect.right - rect.left;
                let height = rect.bottom - rect.top;
                let _ = SetWindowPos(
                    self.parent,
                    Some(HWND_TOPMOST),
                    rect.left,
                    rect.top,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
                let _ = SetWindowPos(
                    self.render,
                    None,
                    0,
                    0,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
            if show != self.visible {
                if show {
                    show_overlay(self.parent);
                } else {
                    let _ = ShowWindow(self.parent, SW_HIDE);
                }
                self.visible = IsWindowVisible(self.parent).as_bool();
            }
        }
    }

    pub fn visible(&self) -> bool {
        self.visible
    }
}

pub fn keep_below_panel(window: HWND, panel: HWND) {
    unsafe {
        if IsWindowVisible(panel).as_bool()
            && GetWindowLongPtrW(panel, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0
        {
            let _ = SetWindowPos(
                window,
                Some(panel),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.parent);
        }
    }
}

pub fn pump_messages() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

pub fn tray_bounds(x: i32, y: i32) -> RECT {
    unsafe {
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(monitor, &mut info);
        info.rcWork
    }
}

pub fn position_tray(hwnd: HWND, area: RECT, x: i32, y: i32) {
    TRAY_HWND.store(hwnd.0 as usize, Ordering::Release);
    unsafe {
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return;
        }
        let mut left = x - (rect.right - rect.left) / 2;
        let mut top = if y < area.top {
            area.top + 8
        } else {
            y - (rect.bottom - rect.top) - 12
        };
        left = left.clamp(
            area.left,
            (area.right - (rect.right - rect.left)).max(area.left),
        );
        top = top.clamp(
            area.top,
            (area.bottom - (rect.bottom - rect.top)).max(area.top),
        );
        let _ = SetWindowPos(
            hwnd,
            None,
            left,
            top,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}
