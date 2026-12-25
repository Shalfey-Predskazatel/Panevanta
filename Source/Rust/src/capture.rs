use crate::{
    cadence::{self, Probe},
    engine::{self, EngineApi, Parameters},
    nr,
    preview::Preview,
    sound::Cue,
    win::{self, Display, Overlay, SourceId},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::Read,
    os::windows::io::{OwnedHandle, AsRawHandle, FromRawHandle},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::{
    Foundation::TypedEventHandler,
    Graphics::{Capture::*, DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat}, SizeInt32},
    Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus,
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::{
            Threading::{CreateEventW, CreateWaitableTimerExW, SetEvent, SetWaitableTimer},
            WinRT::{
                Graphics::Capture::IGraphicsCaptureItemInterop, RO_INIT_MULTITHREADED,
                RoInitialize, RoUninitialize,
            },
        },
        UI::WindowsAndMessaging::{IsWindow, MsgWaitForMultipleObjectsEx, MWMO_INPUTAVAILABLE, QS_ALLINPUT},
    },
    core::{Interface, PCWSTR, Type, factory},
};

type Result<T> = std::result::Result<T, String>;

const DISPLAY_POLL_INTERVAL: Duration = Duration::from_secs(4);
const HDR_WAIT_MESSAGE: &str = "RTX HDR ждёт включения HDR в Windows для экрана вывода.";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub input: i32,
    pub multiplier: i32,
    pub fast_vfg: bool,
    pub height: i32,
    pub quality: i32,
    pub sr: bool,
    pub scale: f32,
    pub hdr: bool,
    pub peak: i32,
    pub nr: bool,
    pub nr_detail: bool,
    pub nr_resolution: i32,
    pub nr_style: u32,
    pub nr_passes: u32,
    pub nr_tone: i32,
    pub nr_structure: i32,
    pub nr_skin: i32,
    pub nr_auto_mask: bool,
    pub nr_ui_correction: bool,
    pub streamer: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            input: 0,
            multiplier: 4,
            fast_vfg: false,
            height: 1080,
            quality: 1,
            sr: true,
            scale: 1.5,
            hdr: true,
            peak: 0,
            nr: true,
            nr_detail: true,
            nr_resolution: 480,
            nr_style: 0,
            nr_passes: 1,
            nr_tone: 100,
            nr_structure: 100,
            nr_skin: 100,
            nr_auto_mask: true,
            nr_ui_correction: true,
            streamer: false,
        }
    }
}

impl Settings {
    pub fn normalized(mut self) -> Self {
        let default = Self::default();
        let tone = 0..=100;
        macro_rules! correct {
            ($field:ident, $values:expr) => {
                if !$values.contains(&self.$field) {
                    self.$field = default.$field;
                }
            };
        }
        correct!(input, [0, 24, 25, 30, 48, 50, 60, 72, 75, 90, 100, 120, 144, 165, 180]);
        correct!(multiplier, [0, 1, 2, 3, 4, 5, 6, 9]);
        correct!(height, [0, 1080, 900, 720]);
        correct!(quality, 0..=2);
        correct!(scale, [1.01, 1.25, 1.5, 2.]);
        if self.peak != 0 && !(120..=10_000).contains(&self.peak) {
            self.peak = 0;
        }
        correct!(nr_resolution, [0, 480, 720, 900, 1080, 1440, 2160]);
        correct!(nr_style, 0..=2);
        correct!(nr_passes, 1..=3);
        correct!(nr_tone, tone);
        correct!(nr_structure, tone);
        correct!(nr_skin, tone);
        self
    }

    pub fn validated(self) -> Result<Self> {
        (self.normalized() == self)
            .then_some(self)
            .ok_or_else(|| "Неподдерживаемое значение настройки.".into())
    }

    fn any(self) -> bool {
        self.multiplier != 1 || self.sr || self.hdr || self.nr
    }

    fn pipeline(self) -> Self {
        let defaults = Self::default();
        Self {
            peak: defaults.peak,
            nr: defaults.nr,
            nr_detail: defaults.nr_detail,
            nr_resolution: defaults.nr_resolution,
            nr_style: defaults.nr_style,
            nr_passes: defaults.nr_passes,
            nr_tone: defaults.nr_tone,
            nr_structure: defaults.nr_structure,
            nr_skin: defaults.nr_skin,
            nr_auto_mask: defaults.nr_auto_mask,
            nr_ui_correction: defaults.nr_ui_correction,
            ..self
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Request {
    source: SourceId,
    settings: Settings,
    panel: usize,
    generation: u64,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub phase: &'static str,
    pub message: String,
    pub input: i32,
    pub factor: i32,
    pub hz: f64,
    pub display_hdr: bool,
    pub hdr_output: bool,
    pub rtx_hdr_active: bool,
    pub hdr_peak_nits: Option<i32>,
    pub auto_input: bool,
    pub cadence_locked: bool,
    pub cadence_observed: Option<f64>,
    pub cadence_error: Option<String>,
    pub capture_fps: Option<f64>,
    pub duplicates: u64,
    pub present_fps: Option<f64>,
    pub latency_ms: Option<f64>,
    pub drops: u64,
    pub resets: u32,
    pub backward_frames: u32,
    pub width: i32,
    pub height: i32,
    pub overlay: bool,
    pub bypassed: bool,
    pub waiting_for_hdr: bool,
    pub log: Option<PathBuf>,
    pub log_available: bool,
    pub nr_width: u32,
    pub nr_height: u32,
    pub nr_ms: Option<f64>,
    pub nr_loading: bool,
    pub nr_error: Option<String>,
    pub streamer: bool,
    pub preview: bool,
}

struct Shared {
    request: Option<Request>,
    status: Status,
    generation: u64,
    completed_generation: u64,
    worker_generation: Option<u64>,
    ready_generation: Option<u64>,
    stop_with_sound: bool,
    sound: bool,
    closed: bool,
}

impl Shared {
    fn new(sound: bool) -> Self {
        Self {
            request: None,
            status: idle("Выберите окно или экран."),
            generation: 0,
            completed_generation: 0,
            worker_generation: None,
            ready_generation: None,
            stop_with_sound: false,
            sound,
            closed: false,
        }
    }
}

pub struct Controller {
    state: Arc<(Mutex<Shared>, Condvar)>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Controller {
    pub fn new(program: PathBuf, sound: bool) -> Self {
        let state = Arc::new((Mutex::new(Shared::new(sound)), Condvar::new()));
        let worker_state = Arc::clone(&state);
        let worker = thread::spawn(move || work(&program, &worker_state));
        Self {
            state,
            worker: Mutex::new(Some(worker)),
        }
    }

    pub fn toggle(
        &self,
        source: Option<SourceId>,
        settings: Settings,
        panel: usize,
        start_only: bool,
    ) -> Result<()> {
        let (lock, wake) = &*self.state;
        let mut state = lock.lock().unwrap();
        let mut cue = None;
        if state.request.is_some() {
            if !start_only {
                cue = stop_request(&mut state, "Обработка остановлена.").then_some(Cue::CancelStart);
            }
        } else {
            // This is also the one-slot queue for a restart while the previous
            // renderer drains. The worker never owns two devices concurrently.
            if state.closed {
                return Err("Приложение завершает работу.".into());
            }
            let source = source.ok_or("Выберите источник захвата.")?;
            if settings.streamer && source.screen {
                return Err("Для режима стримера выберите окно.".into());
            }
            if !settings.streamer && !settings.any() {
                return Err("Включите хотя бы один RTX-эффект.".into());
            }
            if source.bounds().is_none() {
                return Err("Источник недоступен. Обновите список.".into());
            }
            state.generation += 1;
            state.request = Some(Request {
                source,
                settings,
                panel,
                generation: state.generation,
            });
            state.status = Status {
                phase: "starting",
                message: "Запускаю захват и RTX…".into(),
                ..Default::default()
            };
            cue = Some(if settings.streamer {
                Cue::Stream
            } else {
                Cue::Start
            });
        }
        let sound = state.sound;
        drop(state);
        if let Some(cue) = cue {
            cue.play(sound);
        }
        wake.notify_all();
        Ok(())
    }

    pub fn stop(&self) {
        let (lock, wake) = &*self.state;
        let mut state = lock.lock().unwrap();
        if state.request.is_some() {
            let play_now = stop_request(&mut state, "Обработка остановлена.");
            let sound = state.sound;
            drop(state);
            if play_now {
                Cue::CancelStart.play(sound);
            }
            wake.notify_all();
        }
    }

    pub fn set_sound(&self, enabled: bool) {
        self.state.0.lock().unwrap().sound = enabled;
    }

    pub fn configure(&self, settings: Settings, sound: bool) {
        let mut state = self.state.0.lock().unwrap();
        state.sound = sound;
        if let Some(request) = &mut state.request {
            request.settings = Settings {
                streamer: request.settings.streamer,
                ..settings
            };
            self.state.1.notify_all();
        }
    }

    pub fn status(&self) -> Status {
        self.state.0.lock().unwrap().status.clone()
    }

    pub fn summary(&self) -> StatusSummary {
        let state = self.state.0.lock().unwrap();
        StatusSummary {
            phase: state.status.phase,
            bypassed: state.status.bypassed,
            waiting_for_hdr: state.status.waiting_for_hdr,
            waiting_for_source: state.status.phase == "running" && !state.status.streamer
                && !state.status.bypassed && !state.status.overlay,
            message: (state.status.phase == "error").then(|| state.status.message.clone()),
        }
    }

    pub fn phase(&self) -> &'static str {
        self.state.0.lock().unwrap().status.phase
    }

    pub fn wait_for_completion(&self, previous: u64) -> Option<u64> {
        let (lock, wake) = &*self.state;
        let state = wake
            .wait_while(lock.lock().unwrap(), |state| {
                !state.closed && state.completed_generation == previous
            })
            .unwrap();
        (!state.closed).then_some(state.completed_generation)
    }

    pub fn shutdown(&self) {
        let (lock, wake) = &*self.state;
        {
            let mut state = lock.lock().unwrap();
            state.request = None;
            state.closed = true;
            wake.notify_all();
        }
        if let Some(worker) = self.worker.lock().unwrap().take() {
            let _ = worker.join();
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusSummary {
    phase: &'static str,
    bypassed: bool,
    waiting_for_hdr: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    waiting_for_source: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

fn idle(message: &str) -> Status {
    Status {
        phase: "idle",
        message: message.into(),
        ..Default::default()
    }
}

fn stop_request(state: &mut Shared, message: &str) -> bool {
    let play_now = state.ready_generation != Some(state.generation);
    // end_tuning restores the user's preferences while the worker is draining.
    // Only a request stopped with feedback enabled may play a late stop cue.
    state.stop_with_sound = state.sound;
    state.request = None;
    if state.worker_generation.is_some() {
        state.status.phase = "stopping";
        state.status.message = message.into();
    } else {
        state.status = idle(message);
        state.completed_generation = state.generation;
    }
    play_now
}

fn retire_worker(shared: &mut Shared, generation: u64) -> bool {
    shared.worker_generation = None;
    if shared.generation == generation {
        return true;
    }
    // A later Start, possibly followed by another Stop, already owns status.
    // Don't publish the old session's error, log, completion or sound over it.
    if shared.request.is_none() {
        shared.status = idle(&shared.status.message);
        shared.completed_generation = shared.generation;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn tray_summary_preserves_visible_state_with_a_smaller_payload() {
        let controller = Controller {
            state: Arc::new((Mutex::new(Shared::new(false)), Condvar::new())),
            worker: Mutex::new(None),
        };
        for (phase, bypassed, waiting_for_hdr) in [
            ("idle", false, false),
            ("error", false, false),
            ("running", false, false),
            ("running", true, true),
            ("stopping", false, false),
        ] {
            {
                let mut state = controller.state.0.lock().unwrap();
                state.status.phase = phase;
                state.status.bypassed = bypassed;
                state.status.waiting_for_hdr = waiting_for_hdr;
                state.status.message = "Нет доступной видеокарты NVIDIA для RTX.".into();
            }
            let full = serde_json::to_value(controller.status()).unwrap();
            let summary = serde_json::to_value(controller.summary()).unwrap();
            let waiting = phase == "running" && !bypassed;
            assert_eq!(summary.get("waitingForSource").is_some(), waiting);
            if phase == "error" {
                assert_eq!(summary["message"], full["message"]);
                assert_eq!(summary.as_object().unwrap().len(), 4);
            } else {
                assert!(summary.get("message").is_none());
                assert_eq!(summary.as_object().unwrap().len(), if waiting { 4 } else { 3 });
            }
            for key in ["phase", "bypassed", "waitingForHdr"] {
                assert_eq!(summary.get(key).unwrap(), full.get(key).unwrap());
            }
            let (full_bytes, summary_bytes) = (full.to_string().len(), summary.to_string().len());
            assert!(summary_bytes < full_bytes);
            println!("{phase}: {full_bytes} -> {summary_bytes} bytes");
        }
    }

    #[test]
    fn parks_normal_hdr_only_capture_while_windows_uses_sdr() {
        let hdr_only = Settings {
            hdr: true,
            sr: false,
            nr: false,
            multiplier: 1,
            ..Settings::default()
        };
        assert_eq!(bypass_message(hdr_only, false), Some(HDR_WAIT_MESSAGE));
        assert_eq!(bypass_message(hdr_only, true), None);
        assert_eq!(bypass_message(Settings { streamer: true, ..hdr_only }, false), None);
        assert_eq!(bypass_message(Settings { sr: true, ..hdr_only }, false), None);
        assert_eq!(bypass_message(Settings { multiplier: 0, ..hdr_only }, false), None);
        assert_ne!(bypass_message(Settings { hdr: false, ..hdr_only }, false), Some(HDR_WAIT_MESSAGE));
    }

    #[test]
    fn gpu_retry_is_bounded_and_cancellable() {
        use windows::Win32::Graphics::Dxgi::DXGI_ERROR_NOT_FOUND;
        let missing = || Err::<(), _>(windows::core::Error::from_hresult(DXGI_ERROR_NOT_FOUND));
        let mut calls = 0;
        let mut waits = Vec::new();
        open_device(|| {
            calls += 1;
            if calls < 3 { missing() } else { Ok(()) }
        }, |d| { waits.push(d.as_millis()); true }).unwrap();
        assert_eq!(calls, 3);
        assert_eq!(waits, [150, 350]);
        waits.clear();
        let err = open_device(missing, |d| { waits.push(d.as_millis()); true }).unwrap_err();
        assert!(err.contains("0x887A0002"));
        assert_eq!(waits, [150, 350, 750]);
        calls = 0;
        assert!(open_device(|| { calls += 1; missing() }, |_| false).is_err());
        assert_eq!(calls, 1);
        open_device(|| Ok(()), |_| panic!("healthy GPU must not wait")).unwrap();
        let failed = || Err::<(), _>(windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL));
        assert!(open_device(failed, |_| panic!("unrelated error must not wait")).is_err());
    }

    #[test]
    #[ignore = "requires a test window and no available NVIDIA adapter"]
    fn live_missing_gpu_retry() {
        let source = SourceId {
            screen: false,
            handle: std::env::var("PANEVANTA_TEST_HDR_HWND").unwrap().parse().unwrap(),
        };
        let controller = Controller::new(PathBuf::from(std::env::var_os("PANEVANTA_TEST_PROGRAM").unwrap()), false);
        let settings = Settings { input: 0, multiplier: 1, sr: true, hdr: false, nr: false, ..Settings::default() };
        let mut attempts = Vec::new();
        for _ in 0..3 {
            let result = controller.toggle(Some(source), settings, 0, true);
            let deadline = Instant::now() + Duration::from_secs(5);
            while controller.phase() == "starting" && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(20));
            }
            let s = controller.status();
            println!("{} {} {:?}", s.phase, s.message, result);
            attempts.push(s.phase == "error" && s.message.contains("0x887A0002") && !s.log_available);
        }
        controller.shutdown();
        assert_eq!(attempts, [true; 3]);
    }

    #[test]
    #[ignore = "requires a 30 FPS single-channel window fixture"]
    fn live_auto_color_cadence() {
        let source = SourceId {
            screen: false,
            handle: std::env::var("PANEVANTA_TEST_HDR_HWND").unwrap().parse().unwrap(),
        };
        let program = PathBuf::from(std::env::var_os("PANEVANTA_TEST_PROGRAM").unwrap());
        // Run the detector inside the normal capture worker's WinRT lifetime.
        let controller = Controller::new(program, false);
        let settings = Settings { input: 0, multiplier: 1, sr: true, hdr: false, nr: false, ..Settings::default() };
        let result = controller.toggle(Some(source), settings, 0, true);
        let start = Instant::now();
        let status = loop {
            let s = controller.status();
            if result.is_err() || s.cadence_locked || s.phase == "error" || start.elapsed() >= Duration::from_secs(12) {
                break s;
            }
            thread::sleep(Duration::from_millis(100));
        };
        controller.stop();
        controller.shutdown();
        result.unwrap();
        println!("Observed={:?}, rate={}, locked={}, time={:?}, error={:?}", status.cadence_observed, status.input, status.cadence_locked, start.elapsed(), status.cadence_error);
        assert!(status.cadence_locked, "{}", status.message);
        assert_eq!(status.input, 30);
    }

    #[test]
    #[ignore = "requires a controlled window repainting 12 distinct images per second on NVIDIA"]
    fn live_unique_to_sixty() {
        let source = SourceId {
            screen: false,
            handle: std::env::var("PANEVANTA_TEST_HDR_HWND").unwrap().parse().unwrap(),
        };
        let controller = Controller::new(PathBuf::from(std::env::var_os("PANEVANTA_TEST_PROGRAM").unwrap()), false);
        let settings = Settings { input: 0, multiplier: 9, quality: 0, sr: false, nr: false, hdr: false, ..Settings::default() };
        controller.toggle(Some(source), settings, 0, true).unwrap();
        let mut samples = vec![];
        for i in 0..20 {
            thread::sleep(Duration::from_millis(500));
            let s = controller.status();
            println!("{i} {} in={:?} out={:?} dup={} resets={} drops={} {}",s.phase,s.capture_fps,s.present_fps,s.duplicates,s.resets,s.drops,s.message);
            if s.phase == "error" { break; }
            if i>=6 && let (Some(a),Some(b))=(s.capture_fps,s.present_fps) {
                samples.push((a,b));
            }
        }
        let status = controller.status();
        controller.stop();
        controller.shutdown();
        println!("log={:?}",status.log);
        assert!(samples.len()>=8);
        let input = samples.iter().map(|x| x.0).sum::<f64>() / samples.len() as f64;
        let output = samples.iter().map(|x| x.1).sum::<f64>() / samples.len() as f64;
        println!("distinct={input:.2}, output={output:.2}");
        assert!((10.0..14.0).contains(&input));
        assert!((56.0..63.0).contains(&output));
        assert!(status.duplicates > 20);
        assert_eq!(status.resets,0);
    }

    #[test]
    #[ignore = "requires moving window fixture and NVIDIA runtime"]
    fn live_window_throughput() {
        let source = SourceId {
            screen: false,
            handle: std::env::var("PANEVANTA_TEST_HDR_HWND").unwrap().parse().unwrap(),
        };
        let controller = Controller::new(PathBuf::from(std::env::var_os("PANEVANTA_TEST_PROGRAM").unwrap()), false);
        let settings = Settings { input: 30, multiplier: 2, sr: true, nr: false, hdr: false, ..Settings::default() };
        let result = controller.toggle(Some(source), settings, 0, true);
        let deadline = Instant::now() + Duration::from_secs(9);
        let mut samples = Vec::new();
        while result.is_ok() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(500));
            let s = controller.status();
            if s.phase == "error" { println!("{}", s.message); break; }
            if let (Some(input), Some(output)) = (s.capture_fps, s.present_fps) {
                samples.push((input, output));
                println!("capture={input:.2} present={output:.2} latency={:.1}ms drops={} resets={}",
                    s.latency_ms.unwrap_or(-1.), s.drops, s.resets);
                if samples.len() >= 10 { break; }
            }
        }
        controller.stop();
        controller.shutdown();
        result.unwrap();
        assert!(samples.len() >= 5);
        let avg = |index: fn(&(f64, f64)) -> f64| samples.iter().map(index).sum::<f64>() / samples.len() as f64;
        let input = avg(|p| p.0);
        let output = avg(|p| p.1);
        println!("mean capture={input:.2}, mean output={output:.2}");
        if std::env::var_os("PANEVANTA_TEST_CONTINUOUS").is_some() {
            assert!(input >= 27. && output >= 52.);
        }
    }

    #[test]
    fn a_muted_profile_cannot_play_a_late_stop_after_preferences_restore() {
        let mut state = Shared::new(false);
        state.generation = 1;
        state.worker_generation = Some(1);
        state.ready_generation = Some(1);
        stop_request(&mut state, "Автоподбор завершён");
        state.sound = true;
        assert!(!state.stop_with_sound);
        stop_request(&mut state, "Завершение сеанса");
        assert!(state.stop_with_sound);
    }

    #[test]
    #[ignore = "requires a moving test window and NVIDIA DLSS NR"]
    fn live_nr_cancel_and_restart() {
        let source = SourceId {
            screen: false,
            handle: std::env::var("PANEVANTA_TEST_HDR_HWND").unwrap().parse().unwrap(),
        };
        let controller = Controller::new(PathBuf::from(std::env::var_os("PANEVANTA_TEST_PROGRAM").unwrap()), false);
        let settings = Settings { input: 30, multiplier: 1, sr: true, nr: true, hdr: false, ..Settings::default() };
        let initial = nr::CREATIONS.load(Ordering::Relaxed);
        let wait = |timeout: u64, ready: fn(&Status) -> bool| {
            let start = Instant::now();
            loop {
                let status = controller.status();
                if ready(&status) { return Some(start.elapsed()); }
                if status.phase == "error" || status.nr_error.is_some() || start.elapsed().as_secs() >= timeout {
                    println!("{} {} {:?}", status.phase, status.message, status.nr_error);
                    return None;
                }
                thread::sleep(Duration::from_millis(10));
            }
        };
        let outcome = (|| -> Result<(Duration, Duration, Duration)> {
            controller.toggle(Some(source), settings, 0, true)?;
            let init = Instant::now();
            while nr::CREATIONS.load(Ordering::Relaxed) == initial {
                if init.elapsed().as_secs() >= 10 { return Err("NR initialization did not start".into()); }
                thread::sleep(Duration::from_millis(5));
            }
            controller.stop();
            let stop = wait(18, |s| s.phase == "idle").ok_or("stop timed out")?;
            println!("Stop during pending NR load: {stop:?}");
            controller.toggle(Some(source), settings, 0, true)?;
            let restart = wait(10, |s| s.phase == "running").ok_or("restart timed out")?;
            let nr = wait(23, |s| s.nr_ms.is_some()).ok_or("NR failed to restart")?;
            println!("Next session running in {restart:?}, NR ready another {nr:?} later");
            Ok((stop, restart, nr))
        })();
        controller.stop();
        controller.shutdown();
        let (stop, restart, _) = outcome.unwrap();
        assert!(stop < Duration::from_millis(1500), "{stop:?}");
        assert!(restart < Duration::from_secs(4), "{restart:?}");
    }

    #[test]
    #[ignore = "requires a moving test window and the NVIDIA NR runtime"]
    fn live_nr_across_pipeline_changes() {
        let source = SourceId {
            screen: false,
            handle: std::env::var("PANEVANTA_TEST_HDR_HWND").unwrap().parse().unwrap(),
        };
        let controller = Controller::new(PathBuf::from(std::env::var_os("PANEVANTA_TEST_PROGRAM").unwrap()), false);
        let settings = Settings { input: 30, multiplier: 2, sr: false, nr: true, hdr: false, ..Settings::default() };
        let loads = || nr::CREATIONS.load(Ordering::Relaxed);
        let before = loads();
        let start = Instant::now();
        let wait = |factor: i32, await_model: bool, timeout: u64| {
            let deadline = Instant::now() + Duration::from_secs(timeout);
            loop {
                let s = controller.status();
                if s.phase == "error" || s.nr_error.is_some() || Instant::now() >= deadline {
                    println!("{} {:?} phase={} factor={} loads={}", s.message, s.nr_error, s.phase, s.factor, loads());
                    break false;
                }
                if s.factor == factor && loads() > before &&
                    (!await_model || (s.phase == "running" && s.nr_ms.is_some() && s.present_fps.is_some()))
                {
                    println!("factor={factor} time={:?} phase={} nr={} ms={:?} loads={} resets={}",
                        start.elapsed(), s.phase, s.nr_height, s.nr_ms, loads()-before, s.resets);
                    break s.resets == 0;
                }
                thread::sleep(Duration::from_millis(25));
            }
        };
        let result = controller.toggle(Some(source), settings, 0, true);
        let test = || {
            if !wait(2, false, 12) { return false; }
            controller.configure(Settings { multiplier: 4, ..settings }, false);
            if !wait(4, true, 20) { return false; }
            controller.configure(Settings { input: 60, multiplier: 1, ..settings }, false);
            wait(1, true, 5)
        };
        let passed = result.is_ok() && test();
        controller.stop();
        controller.shutdown();
        result.unwrap();
        assert!(passed);
        assert_eq!(loads() - before, 1);
    }

    #[test]
    #[ignore = "requires a non-animated test window and the NVIDIA runtime"]
    fn live_paused_window_start() {
        let source = SourceId {
            screen: false,
            handle: std::env::var("PANEVANTA_TEST_HDR_HWND").unwrap().parse().unwrap(),
        };
        for factor in [2, 4, 1] {
            let controller = Controller::new(PathBuf::from(std::env::var_os("PANEVANTA_TEST_PROGRAM").unwrap()), false);
            let settings = Settings { input: 30, multiplier: factor, sr: true, nr: false, hdr: false, ..Settings::default() };
            let start = Instant::now();
            let result = controller.toggle(Some(source), settings, 0, true);
            let status = loop {
                let s = controller.status();
                if result.is_err() || s.phase != "starting" || start.elapsed() > Duration::from_secs(10) {
                    break s;
                }
                thread::sleep(Duration::from_millis(25));
            };
            let first = start.elapsed();
            controller.stop();
            controller.shutdown();
            result.unwrap();
            println!("paused source x{factor}: {:?} phase={} ready={first:?} drops={} resets={}", status.log, status.phase, status.drops, status.resets);
            assert_eq!(status.phase, "running", "{}", status.message);
            assert_eq!(status.resets, 0);
        }
    }

    #[test]
    #[ignore = "requires a non-animated test window and a packaged NVIDIA runtime"]
    fn live_paused_pipeline_changes() {
        let source = SourceId {
            screen: false,
            handle: std::env::var("PANEVANTA_TEST_HDR_HWND").unwrap().parse().unwrap(),
        };
        let controller = Controller::new(PathBuf::from(std::env::var_os("PANEVANTA_TEST_PROGRAM").unwrap()), false);
        let base = Settings { input: 30, multiplier: 1, sr: true, nr: false, hdr: false, ..Settings::default() };
        let mut previous = None;
        let mut success = 0;
        for (index, settings) in [
            base,
            Settings { multiplier: 2, ..base },
            Settings { multiplier: 4, sr: false, ..base },
            Settings { height: 720, ..base },
            base,
        ].into_iter().enumerate() {
            let started = Instant::now();
            if index == 0 {
                controller.toggle(Some(source), settings, 0, true).unwrap();
            } else {
                controller.configure(settings, false);
            }
            let timeout = Duration::from_secs(if index == 0 { 10 } else { 4 });
            let status = loop {
                let s = controller.status();
                if s.phase == "error" || started.elapsed() > timeout ||
                   (s.phase == "running" && s.log != previous && s.factor == settings.multiplier) {
                    break s;
                }
                thread::sleep(Duration::from_millis(20));
            };
            println!("paused change {index} phase={} x{} {:?} after {:?} resets={} {}",
                status.phase, status.factor, status.log, started.elapsed(), status.resets, status.message);
            if status.phase != "running" || status.log == previous || status.factor != settings.multiplier ||
                status.resets != 0 || started.elapsed() > timeout { break; }
            previous = status.log;
            success += 1;
            thread::sleep(Duration::from_millis(350));
        }
        controller.stop();
        controller.shutdown();
        assert_eq!(success, 5);
    }

    #[test]
    #[ignore = "requires a non-animated test window and NVIDIA DLSS NR"]
    fn live_paused_nr_changes() {
        let source = SourceId {
            screen: false,
            handle: std::env::var("PANEVANTA_TEST_HDR_HWND").unwrap().parse().unwrap(),
        };
        let controller = Controller::new(PathBuf::from(std::env::var_os("PANEVANTA_TEST_PROGRAM").unwrap()), false);
        let base = Settings { input: 30, multiplier: 2, sr: false, nr: true, hdr: false, ..Settings::default() };
        let before = nr::CREATIONS.load(Ordering::Relaxed);
        let renders = |s: &Status| s.log.as_deref()
            .and_then(|file| std::fs::read_to_string(file).ok())
            .map_or(0, |text| text.lines().filter(|line| line.starts_with("PANE_RENDER ")).count());
        let mut previous = 0;
        let mut success = 0;
        for (index, settings) in [
            base,
            Settings { nr_style: 2, ..base },
            Settings { nr: false, ..base },
            Settings { nr_tone: 50, ..base },
        ].into_iter().enumerate() {
            let started = Instant::now();
            if index == 0 {
                controller.toggle(Some(source), settings, 0, true).unwrap();
            } else {
                controller.configure(settings, false);
            }
            let timeout = Duration::from_secs(if index == 0 { 18 } else { 4 });
            let status = loop {
                let s = controller.status();
                if s.phase == "error" || s.nr_error.is_some() || started.elapsed() > timeout ||
                   (s.phase == "running" && s.nr_ms.is_some() == settings.nr && renders(&s) > previous) {
                    break s;
                }
                thread::sleep(Duration::from_millis(40));
            };
            let count = renders(&status);
            println!("paused nr {index} phase={} nr={:?} renders={count} after {:?} resets={} {:?}",
                status.phase, status.nr_ms, started.elapsed(), status.resets, status.nr_error);
            if status.phase != "running" || status.nr_ms.is_some() != settings.nr || status.nr_error.is_some()
                || count <= previous || status.resets != 0 || started.elapsed() > timeout { break; }
            thread::sleep(Duration::from_millis(600));
            previous = renders(&status);
            if previous != count { break; }
            success += 1;
        }
        controller.stop();
        controller.shutdown();
        assert_eq!(success, 4);
        assert_eq!(nr::CREATIONS.load(Ordering::Relaxed) - before, 1);
    }

    #[test]
    #[ignore = "requires a moving test window and NVIDIA DLSS NR"]
    fn live_nr_release_and_reload() {
        let source = SourceId {
            screen: false,
            handle: std::env::var("PANEVANTA_TEST_HDR_HWND").unwrap().parse().unwrap(),
        };
        let controller = Controller::new(PathBuf::from(std::env::var_os("PANEVANTA_TEST_PROGRAM").unwrap()), false);
        let settings = Settings { input: 30, multiplier: 1, sr: true, nr: true, hdr: false, ..Settings::default() };
        let released = || nr::RELEASES.load(Ordering::Relaxed);
        let initial = released();
        let wait = |enabled: bool, count: usize| {
            let started = Instant::now();
            loop {
                let s = controller.status();
                if s.phase == "error" || s.nr_error.is_some() || started.elapsed() > nr::IDLE_TIMEOUT + Duration::from_secs(16) {
                    println!("{} {:?} ms={:?} releases={}", s.message, s.nr_error, s.nr_ms, released());
                    return false;
                }
                if s.phase == "running" && s.nr_ms.is_some() == enabled && released() == initial + count {
                    println!("NR={enabled}, releases={count}, elapsed={:?}, fps={:?}, resets={}", started.elapsed(), s.present_fps, s.resets);
                    return s.resets == 0;
                }
                thread::sleep(Duration::from_millis(40));
            }
        };
        let test = || {
            let off = Settings { nr: false, ..settings };
            if !wait(true, 0) { return false; }
            controller.configure(off, false);
            if !wait(false, 0) { return false; }
            controller.configure(settings, false);
            if !wait(true, 0) { return false; }
            controller.configure(off, false);
            if !wait(false, 1) { return false; }
            controller.configure(settings, false);
            wait(true, 1)
        };
        let result = controller.toggle(Some(source), settings, 0, true);
        let passed = result.is_ok() && test();
        controller.stop();
        controller.shutdown();
        result.unwrap();
        assert!(passed);
    }

    #[test]
    #[ignore = "requires a moving test window on an HDR display and a packaged NVIDIA runtime"]
    fn live_hdr_auto_manual_roundtrip() {
        check_hdr_roundtrip(false);
        check_hdr_roundtrip(true);
    }

    fn check_hdr_roundtrip(combined: bool) {
        let source = SourceId {
            screen: false,
            handle: std::env::var("PANEVANTA_TEST_HDR_HWND").unwrap().parse().unwrap(),
        };
        assert!(unsafe { IsWindow(Some(source.window())).as_bool() });
        let display = win::query_display(source).unwrap();
        assert!(display.hdr);
        let auto = display.peak_nits.unwrap();
        let manual = if auto == 350 { 320 } else { 350 };
        let controller = Controller::new(PathBuf::from(std::env::var_os("PANEVANTA_TEST_PROGRAM").unwrap()), false);
        let settings = Settings {
            input: 30,
            multiplier: if combined { 2 } else { 1 },
            sr: combined,
            nr: false,
            hdr: true,
            peak: 0,
            ..Settings::default()
        };
        let result = controller.toggle(Some(source), settings, 0, true);
        let mut observed = Vec::new();
        if result.is_ok() {
            for peak in [0, manual, 0] {
                controller.configure(Settings { peak, ..settings }, false);
                let expected = if peak == 0 { auto } else { peak };
                let deadline = Instant::now() + Duration::from_secs(8);
                loop {
                    let status = controller.status();
                    if status.hdr_peak_nits == Some(expected) || status.phase == "error" || Instant::now() >= deadline {
                        println!("combined={combined} request={peak} applied={:?} {} {}", status.hdr_peak_nits, status.phase, status.message);
                        observed.push(status.hdr_peak_nits);
                        break;
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }
        }
        controller.stop();
        controller.shutdown();
        result.unwrap();
        assert_eq!(observed, [Some(auto), Some(manual), Some(auto)]);
    }

    #[test]
    #[ignore = "requires the HWND of a test window on an SDR display"]
    fn hdr_only_worker_waits_on_a_live_sdr_window() {
        let source = SourceId {
            screen: false,
            handle: std::env::var("PANEVANTA_TEST_SDR_HWND").unwrap().parse().unwrap(),
        };
        assert!(unsafe { IsWindow(Some(source.window())).as_bool() });
        assert!(!win::display(source).hdr);

        let controller = Controller::new(PathBuf::new(), false);
        let settings = Settings {
            hdr: true,
            sr: false,
            nr: false,
            multiplier: 1,
            ..Settings::default()
        };
        let result = controller.toggle(Some(source), settings, 0, true);
        let deadline = Instant::now() + Duration::from_secs(2);
        let status = loop {
            let status = controller.status();
            if status.waiting_for_hdr || status.phase == "error" || Instant::now() >= deadline {
                break status;
            }
            thread::sleep(Duration::from_millis(10));
        };
        controller.stop();
        controller.shutdown();

        result.unwrap();
        assert_eq!(status.phase, "running", "{}", status.message);
        assert_eq!(status.message, HDR_WAIT_MESSAGE);
        assert!(status.bypassed && status.waiting_for_hdr);
        assert!(!status.log_available && !status.hdr_output);
        assert_eq!(status.hdr_peak_nits, None);
    }

    #[test]
    fn draining_worker_preserves_restart_and_its_cancellation() {
        let mut state = Shared::new(false);
        state.worker_generation = Some(41);
        state.generation = 42;
        let next = Request {
            source: SourceId { screen: false, handle: 123 },
            generation: 42,
            settings: Settings::default(),
            panel: 0,
        };
        state.request = Some(next);
        state.status.phase = "starting";
        assert!(!retire_worker(&mut state, 41));
        assert!(state.request == Some(next));
        assert_eq!(state.status.phase, "starting");
        assert_eq!(state.completed_generation, 0);
        state.worker_generation = Some(41);
        stop_request(&mut state, "Отменено");
        assert!(!retire_worker(&mut state, 41));
        assert!(state.request.is_none());
        assert_eq!(state.status.phase, "idle");
        assert_eq!(state.completed_generation, 42);
        assert_eq!(state.status.message, "Отменено");
        assert_eq!(state.worker_generation, None);
    }

    #[test]
    #[ignore = "requires a local motion fixture and the NVIDIA runtime"]
    fn live_rapid_restart() {
        let source = SourceId {
            screen: false,
            handle: std::env::var("PANEVANTA_TEST_HDR_HWND").unwrap().parse().unwrap(),
        };
        let controller = Controller::new(PathBuf::from(std::env::var_os("PANEVANTA_TEST_PROGRAM").unwrap()), false);
        let settings = Settings { input: 30, multiplier: 1, sr: true, nr: false, hdr: false, ..Settings::default() };
        for round in 0..8 {
            let start = Instant::now();
            controller.toggle(Some(source), settings, 0, round % 2 == 0).unwrap();
            while controller.phase() == "starting" && start.elapsed() < Duration::from_secs(8) {
                thread::sleep(Duration::from_millis(10));
            }
            let current = controller.status();
            println!("launch {}: {} {:?}", round + 1, current.phase, start.elapsed());
            assert_eq!(current.phase, "running", "{}", current.message);
            controller.stop();
            // Simulate a rapid start-stop-start while the worker is closing.
            if round % 2 == 0 {
                controller.toggle(Some(source), settings, 0, true).unwrap();
                controller.stop();
            }
        }
        let start = Instant::now();
        while controller.phase() == "stopping" && start.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(controller.phase(), "idle");
        let state = controller.state.0.lock().unwrap();
        assert_eq!(state.completed_generation, state.generation);
        drop(state);
        controller.shutdown();
    }

    #[test]
    fn cancelling_start_while_worker_is_waiting_returns_to_idle() {
        let mut state = Shared::new(false);
        state.status.phase = "starting";
        state.generation = 1;
        assert!(stop_request(&mut state, "Обработка остановлена."));
        assert_eq!(state.status.phase, "idle");
        assert_eq!(state.completed_generation, 1);

        state.generation = 2;
        state.worker_generation = Some(2);
        state.ready_generation = Some(2);
        assert!(!stop_request(&mut state, "Обработка остановлена."));
        assert_eq!(state.status.phase, "stopping");
        assert_eq!(state.completed_generation, 1);
    }

    #[test]
    fn bypass_finishes_when_the_selected_window_is_gone() {
        let request = Request {
            source: SourceId {
                screen: false,
                handle: 0,
            },
            settings: Settings {
                hdr: false,
                sr: false,
                nr: false,
                multiplier: 1,
                ..Settings::default()
            },
            panel: 0,
            generation: 1,
        };
        let mut shared = Shared::new(false);
        shared.request = Some(request);
        let state = Arc::new((Mutex::new(shared), Condvar::new()));
        let worker_state = Arc::clone(&state);
        let (sender, receiver) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut attempt = 0;
            let _ = sender.send(run(Path::new(""), &worker_state, request, &mut attempt, &mut nr::Live::default()));
        });
        let result = receiver.recv_timeout(Duration::from_secs(2));
        state.0.lock().unwrap().request = None;
        state.1.notify_all();
        worker.join().unwrap();
        assert_eq!(result.unwrap().unwrap_err(), "Источник недоступен.");
    }

    #[test]
    fn render_log_recognizes_hdr_transitions_and_incomplete_lines() {
        use std::io::Write;

        let log = std::env::temp_dir().join(format!(
            "panevanta-render-log-test-{}-{}.log",
            std::process::id(),
            win::qpc()
        ));
        std::fs::write(
            &log,
            b"Panevanta native D3D11/CUDA 1920x1080\r\nNVIDIA RTX Video HDR enabled. Target peak: 500 nits.\r\nOutput color space RGB_FULL_",
        )
        .unwrap();
        let mut metrics = Metrics::default();
        let mut status = Status {
            input: 30,
            ..Default::default()
        };
        let times = [(0, 0); 1024];
        metrics.read(&log, &mut status, 1, &times);
        assert!(status.log_available);
        assert!(!status.hdr_output);
        let time = win::qpc();
        {
            let mut file = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
            write!(
                file,
                "G2084_NONE_P2020\r\nPANE_RENDER 1 {time} 0.00000000 0\r\n"
            )
            .unwrap();
        }
        metrics.read(&log, &mut status, 1, &times);
        assert!(status.hdr_output);
        assert_eq!(metrics.last_qpc, time);
        assert!(metrics.pending.is_empty());
        assert_eq!(status.hdr_peak_nits, None);
        std::fs::OpenOptions::new()
            .append(true)
            .open(&log)
            .unwrap()
            .write_all(b"PANE_HDR_PEAK 500\r\nPANE_HDR_PEAK 750\r\nPANE_DROPS 7\r\n")
            .unwrap();
        metrics.read(&log, &mut status, 1, &times);
        assert_eq!(status.hdr_peak_nits, Some(750));
        assert_eq!(status.drops, 7);
        assert_eq!(metrics.last_qpc, time);
        std::fs::OpenOptions::new()
            .append(true)
            .open(&log)
            .unwrap()
            .write_all(b"Output color space RGB_FULL_G22_NONE_P709\r\n")
            .unwrap();
        metrics.read(&log, &mut status, 1, &times);
        assert!(!status.hdr_output);
        assert_eq!(status.hdr_peak_nits, None);
        drop(metrics);
        std::fs::remove_file(log).unwrap();
    }
}

fn work(program: &Path, state: &(Mutex<Shared>, Condvar)) {
    let apartment = Apartment::enter();
    let mut attempt = 0;
    let mut model = nr::Live::default();
    loop {
        let request = {
            let (lock, wake) = state;
            let mut shared = lock.lock().unwrap();
            while shared.request.is_none() && !shared.closed {
                shared = wake.wait(shared).unwrap();
            }
            if shared.closed {
                return;
            }
            let request = shared.request.unwrap();
            shared.worker_generation = Some(request.generation);
            request
        };
        let result = match &apartment {
            Ok(_) => run(program, state, request, &mut attempt, &mut model),
            Err(err) => Err(err.clone()),
        };
        model.discard_device();
        let mut shared = state.0.lock().unwrap();
        if shared.closed {
            return;
        }
        if !retire_worker(&mut shared, request.generation) {
            state.1.notify_all();
            continue;
        }
        let cancelled = shared.request.is_none();
        shared.request = None;
        let last_log = shared.status.log.take();
        let log_available = shared.status.log_available;
        let played_ready = shared.ready_generation == Some(request.generation);
        let (status, cue) = match (cancelled, result) {
            (true, _) => (
                idle(&shared.status.message),
                played_ready.then_some(Cue::Stop),
            ),
            (false, Ok(())) => (
                idle("Обработка остановлена."),
                played_ready.then_some(Cue::Stop),
            ),
            (false, Err(message)) => (
                Status {
                    phase: "error",
                    message,
                    ..Default::default()
                },
                Some(Cue::Error),
            ),
        };
        shared.status = status;
        shared.completed_generation = request.generation;
        shared.status.log = last_log;
        shared.status.log_available = log_available;
        let sound = shared.sound && (!cancelled || shared.stop_with_sound);
        state.1.notify_all();
        drop(shared);
        if let Some(cue) = cue {
            cue.play(sound);
        }
    }
}

fn run(
    program: &Path,
    state: &(Mutex<Shared>, Condvar),
    first: Request,
    attempt: &mut u64,
    model: &mut nr::Live,
) -> Result<()> {
    let mut api = None;
    let preview = if first.settings.streamer {
        let source = first.source.bounds().ok_or("Источник недоступен.")?;
        let area = first
            .source
            .work_area()
            .ok_or("Не найден монитор для окна вывода.")?;
        Some(Preview::new(
            area,
            (source.right - source.left, source.bottom - source.top),
            first.panel,
        )?)
    } else {
        None
    };
    let mut capture = None;
    let mut next_size = None;
    let mut resets = 0;
    let mut previous_lag = None;
    let mut locked = 0;
    let mut auto = None;
    loop {
        let Some(request) = state
            .0
            .lock()
            .unwrap()
            .request
            .filter(|r| r.generation == first.generation)
        else {
            return Ok(());
        };
        let display = win::display(request.source);
        if let Some(message) = bypass_message(request.settings, display.hdr) {
            let source_available = if request.source.screen {
                request.source.monitor_size().is_some()
            } else {
                unsafe { IsWindow(Some(request.source.window())).as_bool() }
            };
            if !source_available {
                return Err("Источник недоступен.".into());
            }
            model.discard_device();
            capture.take();
            auto.take();
            next_size = None;
            locked = 0;
            previous_lag = None;
            publish(
                state,
                request,
                &Status {
                    phase: "running",
                    bypassed: true,
                    waiting_for_hdr: request.settings.hdr,
                    message: message.into(),
                    hz: display.hz,
                    display_hdr: display.hdr,
                    ..Default::default()
                },
            );
            let shared = state.0.lock().unwrap();
            // While bypassed there is no capture item to notify us if a source closes.
            drop(
                state
                    .1
                    .wait_timeout_while(shared, DISPLAY_POLL_INTERVAL, |shared| {
                        shared.request == Some(request)
                    })
                    .unwrap(),
            );
            continue;
        }
        if api.is_none() {
            api = Some(EngineApi::load(program)?);
        }
        let api = api.as_ref().unwrap();
        // Avoid starting a second D3D capture if the primary device is unavailable.
        if capture.is_none() {
            let device = Capture::new(api, request.source, next_size.take(), |delay| {
                let mut shared = state.0.lock().unwrap();
                let current = |s: &Shared| !s.closed && s.request.is_some_and(|r| r.generation == request.generation);
                if !current(&shared) { return false; }
                shared.status.message = "Ожидание видеокарты NVIDIA…".into();
                let (shared, _) = state.1.wait_timeout_while(shared, delay, |s| current(s)).unwrap();
                current(&shared)
            })?;
            capture = Some(device);
        }
        let target60 = request.settings.multiplier == 9;
        if request.settings.input == 0 && !target60 {
            if auto.is_none() && locked == 0 {
                auto = Some(Automatic::start(program.to_path_buf(), request.source));
            }
        } else {
            auto.take();
            locked = 0;
        }
        let input = match (request.settings.input, locked) {
            _ if target60 => 60,
            (0, 0) => 30,
            (0, rate) | (rate, _) => rate,
        };
        let output_display = preview
            .as_ref()
            .map_or(display, |window| win::display(window.monitor_source()));
        let factor = if request.settings.multiplier == 0 {
            cadence::multiplier(input, output_display.hz)
        } else {
            request.settings.multiplier
        };
        *attempt += 1;
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let log = std::env::temp_dir().join(format!(
            "panevanta-rust-{}-{started}-{attempt}.log",
            std::process::id()
        ));
        let mut confirmed_rate = locked;
        let device = capture.as_mut().unwrap();
        model.begin_session(display);
        let result = session(Pipeline {
            api,
            program,
            state,
            request,
            capture: device,
            nr_pass: model,
            display,
            output_display,
            preview: preview.as_ref(),
            input,
            factor,
            confirmed_rate: &mut confirmed_rate,
            probe: auto.as_ref(),
            log: &log,
            resets,
        })?;
        if confirmed_rate != 0 {
            locked = confirmed_rate;
            auto.take();
        }
        match result {
            End::Stop => return Ok(()),
            End::Change => {}
            End::Size(current) => {
                next_size = Some(current);
                model.discard_device();
                capture.take();
                auto.take();
            }
            End::Cadence(value) => {
                locked = value;
                auto.take();
            }
            End::Lag => {
                let now = Instant::now();
                if previous_lag
                    .is_some_and(|last| now.duration_since(last) < Duration::from_secs(20))
                {
                    return Err("Вывод снова завис после перезапуска. Уменьшите качество, разрешение или множитель кадров и запустите обработку снова.".into());
                }
                previous_lag = Some(now);
                model.discard_device();
                capture.take();
                resets += 1;
            }
        }
    }
}

fn bypass_message(settings: Settings, display_hdr: bool) -> Option<&'static str> {
    let effective = Settings {
        hdr: settings.hdr && display_hdr,
        ..settings
    };
    if settings.streamer || effective.any() {
        None
    } else if settings.hdr {
        Some(HDR_WAIT_MESSAGE)
    } else {
        Some("Эффекты выключены. Выберите эффект для возобновления обработки.")
    }
}

enum End {
    Stop,
    Change,
    Size(SizeInt32),
    Cadence(i32),
    Lag,
}

struct Pipeline<'a> {
    api: &'a EngineApi,
    program: &'a Path,
    state: &'a (Mutex<Shared>, Condvar),
    request: Request,
    capture: &'a mut Capture,
    nr_pass: &'a mut nr::Live,
    display: Display,
    output_display: Display,
    preview: Option<&'a Preview>,
    input: i32,
    factor: i32,
    confirmed_rate: &'a mut i32,
    probe: Option<&'a Automatic>,
    log: &'a Path,
    resets: u32,
}

fn session(pipeline: Pipeline<'_>) -> Result<End> {
    let Pipeline {
        api, program, state, request, capture, nr_pass, display, output_display,
        preview, input, factor, confirmed_rate, probe, log, resets,
    } = pipeline;
    let mut status = Status {
        phase: "starting",
        message: "Подготавливаю вывод…".into(),
        input,
        factor,
        hz: output_display.hz,
        display_hdr: output_display.hdr,
        streamer: preview.is_some(),
        preview: preview.is_some_and(Preview::visible),
        auto_input: request.settings.input == 0 && factor != 9,
        cadence_locked: *confirmed_rate != 0,
        resets,
        log: Some(log.to_owned()),
        ..Default::default()
    };
    publish(state, request, &status);
    let size = capture.size;
    if let Some(window) = preview {
        window.set_aspect(size.Width, size.Height);
    }
    let settings = request.settings;
    let mut monitor_size = request.source.monitor_size().unwrap_or((1920, 1080));
    let pipeline = settings.pipeline();
    let height = if settings.height == 0 {
        size.Height
    } else {
        size.Height.min(settings.height)
    };
    // Keep the requested SR ratio while bounding the surface shared with VFG.
    let height = if settings.fast_vfg && settings.multiplier != 1 {
        let scale = if settings.sr {settings.scale} else {1.0};
        let limit=match (height as f32*scale).round() as i32 {0..=1080=>900.,1081..=1440=>1080.,_=>1440.};
        height.min(((limit / scale) as i32) & !1)
    } else {height};
    let width = if height == size.Height {
        size.Width
    } else {
        (((size.Width as f64 * height as f64 / size.Height as f64).round() as i32) & !1).max(16)
    };
    status.width = width;
    status.height = height;
    let mut parameters = Parameters {
        width,
        height,
        fps: input,
        factor,
        quality: settings.quality,
        sr: settings.sr.into(),
        hdr: (settings.hdr && output_display.hdr).into(),
        display_hdr: output_display.hdr.into(),
        peak: 0,
        white: display.white,
        scale: settings.scale,
    };
    let mut overlay =
        if preview.is_none() {
            let bounds = request.source.bounds().ok_or("Источник недоступен.")?;
            Some(Overlay::new(bounds).map_err(|e| {
                format!("Не удалось создать слой вывода, исключённый из захвата. {e}")
            })?)
        } else {
            None
        };
    let renderer_window = preview
        .map(Preview::render)
        .unwrap_or_else(|| overlay.as_ref().unwrap().render);
    let mut engine: Option<engine::Engine<'_>> = None;
    let mut clock = request
        .source
        .screen
        .then(|| Clock::new(input))
        .transpose()?;
    let mut metrics = Metrics::default();
    let frequency = win::frequency();
    let started = Instant::now();
    let mut last_ui = started;
    let mut last_overlay = started;
    let mut last_display = started;
    let mut last_time = 0;
    let mut first_tick = 0;
    let mut anchor = 0;
    let mut previous_tick = 0;
    let mut sequence_offset = 0;
    let mut previous_nr = None;
    let mut captured = 0;
    let mut sample_times = [(0, 0); 1024];
    let mut pending_settings: Option<(Settings, Instant)> = None;
    let mut last_nr_request = None;
    let mut skipped_holds = 0i64;
    let mut repeated = 0u64;
    let mut refresh_requested = false;

    loop {
        let current = state.0.lock().unwrap().request;
        let Some(current) = current.filter(|active| active.generation == request.generation) else {
            return Ok(End::Stop);
        };
        if preview.is_some_and(Preview::closed) {
            return Ok(End::Stop);
        }
        if bypass_message(current.settings, display.hdr).is_some() {
            return Ok(End::Change);
        }
        let other_settings = current.settings.pipeline();
        if other_settings != pipeline {
            match pending_settings {
                Some((value, since)) if value == other_settings => {
                    if since.elapsed() >= Duration::from_millis(120) {
                        return Ok(End::Change);
                    }
                }
                _ => pending_settings = Some((other_settings, Instant::now())),
            }
        } else {
            pending_settings = None;
        }
        let peak = if settings.hdr {
            output_display.hdr_peak(current.settings.peak).unwrap_or(0)
        } else {
            0
        };
        if peak != parameters.peak {
            parameters.peak = peak;
            if let Some(engine) = &engine {
                engine.set_hdr_peak(peak);
            }
        }

        if *confirmed_rate == 0
            && let Some(rate) = probe
                .map(|probe| probe.rate.load(Ordering::Relaxed))
                .filter(|&rate| rate > 0)
        {
            if rate != input {
                return Ok(End::Cadence(rate));
            }
            *confirmed_rate = rate;
            status.cadence_locked = true;
        }
        if capture.closed.load(Ordering::Relaxed) {
            return Err("Источник закрыт.".into());
        }
        if last_display.elapsed() >= DISPLAY_POLL_INTERVAL {
            last_display = Instant::now();
            monitor_size = request.source.monitor_size().unwrap_or(monitor_size);
            if win::query_display(request.source).is_some_and(|current| current != display)
                || preview.is_some_and(|window|
                    win::query_display(window.monitor_source()).is_some_and(|current| current != output_display)
                )
            {
                return Ok(End::Change);
            }
        }

        win::pump_messages();
        let startup = status.phase == "starting" && engine.is_some();
        let refresh_status = last_ui.elapsed() >= Duration::from_millis(if startup { 32 } else { 240 });
        if refresh_status {
            last_ui = Instant::now();
            nr_pass.maintain(current.settings.nr, last_ui);
            if !current.settings.nr {
                status.nr_loading = false;
                status.nr_width = 0;
                status.nr_height = 0;
                status.nr_ms = None;
                status.nr_error = None;
            }
            if let Some(probe) = probe {
                let observed = f64::from_bits(probe.observed.load(Ordering::Relaxed));
                status.cadence_observed = (observed > 0.).then_some(observed);
                status.cadence_error = probe.error.lock().unwrap().clone();
            }
            let previous_hdr_output = status.hdr_output;
            metrics.read(log, &mut status, captured, &sample_times);
            status.duplicates = repeated;
            if (status.phase == "starting" && status.log_available && metrics.last_qpc > 0)
                || (status.phase == "running" && status.hdr_output != previous_hdr_output)
            {
                status.phase = "running";
                status.message = match (settings.hdr, status.hdr_output, status.display_hdr) {
                    (true, false, true) => "Вывод идёт в SDR. HDR недоступен для этого окна.",
                    (true, false, false) => HDR_WAIT_MESSAGE,
                    _ => "Обработка работает.",
                }
                .into();
            }
            if status.phase == "starting" && started.elapsed() > Duration::from_secs(22) {
                return Err("Движок не вывел первый кадр. Проверьте журнал.".into());
            }
            if (overlay.as_ref().is_some_and(Overlay::visible)
                || preview.is_some_and(Preview::drawable))
                && started.elapsed() >= Duration::from_secs(8)
                && status
                    .capture_fps
                    .is_some_and(|value| value >= input as f64 * 0.5)
                && (metrics.late >= 3
                    || (metrics.last_qpc > 0 && win::qpc() - metrics.last_qpc > frequency * 2))
            {
                return Ok(End::Lag);
            }
            if let Some(window) = preview {
                if status.phase == "running" && !window.visible() {
                    window.show();
                }
                status.preview = window.visible();
            }
        }
        // Follow a moving window and react to focus changes between telemetry
        // polls. A full-screen source has no foreground-window dependency.
        let mut overlay_changed = false;
        if let Some(overlay) = &mut overlay
            && status.phase == "running"
            && (refresh_status || (!request.source.screen && last_overlay.elapsed() >= Duration::from_millis(32)))
        {
            last_overlay = Instant::now();
            let show = request.source.can_show(request.panel);
            let bounds = if show { request.source.bounds() } else { None };
            overlay.update(show && bounds.is_some(), bounds, request.panel);
            overlay_changed = status.overlay != overlay.visible();
            status.overlay = overlay.visible();
        }
        if refresh_status || overlay_changed {
            publish(state, request, &status);
        }

        let mut tick = if let Some(clock) = &mut clock {
            clock.wait()?
        } else {
            capture.wait(if startup { 32 } else { 80 })?;
            0
        };
        let live = current.settings;
        let nr_options = nr::Options::from(live);
        let nr_request = live.nr.then_some((live.nr_resolution, nr_options));
        let Some(mut frame) = capture.latest()? else {
            if let Some(renderer) = &engine {
                engine::Engine::submit(renderer, None, 0, 0)?;
            }
            // A paused window may never send another FrameArrived. Request a
            // single fresh image when the renderer or its NR pass changes.
            if !refresh_requested && pending_settings.is_none()
                && (engine.is_none() || nr_request != last_nr_request
                    || (status.nr_loading && live.nr && nr_pass.can_resume()))
                && started.elapsed() >= Duration::from_millis(150)
                && (last_time == 0 || win::qpc() - last_time >= frequency * 3 / 20)
            {
                capture.refresh(request.source)?;
                refresh_requested = true;
            }
            continue;
        };
        let current_size = frame.0.ContentSize().map_err(message)?;
        if current_size != size {
            return if valid_size(current_size) {
                Ok(End::Size(current_size))
            } else {
                Err("Источник изменил размер на неподдерживаемый.".into())
            };
        }
        let mut time = frame.time()?;
        if time <= last_time || (captured > 0 && win::qpc() - time > frequency / 5) {
            if let Some(renderer) = &engine {
                renderer.submit(None, 0, 0)?;
            }
            continue;
        }
        if engine.is_none() {
            let raw = engine::texture(&frame.0.Surface().map_err(message)?).map_err(message)?;
            engine = Some(api.open(&raw, renderer_window, &parameters, display.hdr, log)?);
            drop(raw);
            if state.0.lock().unwrap().request.is_none() {
                return Ok(End::Stop);
            }
            // A cold GPU may take longer than the age limit. If the source is
            // paused, the image already held here can be the only one it sends.
            // Prefer the other WGC buffer if a newer image arrived in the meantime.
            if win::qpc() - time > frequency / i64::from(input)
                && let Some(newer) = capture.next()?
            {
                let newer_size = newer.0.ContentSize().map_err(message)?;
                if newer_size != size {
                    return if valid_size(newer_size) {
                        Ok(End::Size(newer_size))
                    } else {
                        Err("Источник изменил размер на неподдерживаемый.".into())
                    };
                }
                let new_time = newer.time()?;
                if new_time > time {
                    frame = newer;
                    time = new_time;
                }
            }
        }
        if clock.is_none() {
            if anchor == 0 {
                anchor = time;
            }
            tick = 1 + ((time - anchor) as f64 * input as f64 / frequency as f64).round() as i64;
            if tick <= previous_tick {
                continue;
            }
        }
        let mut texture = engine::texture(&frame.0.Surface().map_err(message)?).map_err(message)?;
        if factor > 1 {
            let changed = engine.as_ref().unwrap().changed(&texture);
            // Keep settings changes and asynchronous model completion visible
            // even when the input picture itself hasn't changed.
            if !changed && nr_request == last_nr_request
                && !(live.nr && status.nr_loading && nr_pass.can_resume())
            {
                repeated += 1;
                skipped_holds += 1;
                previous_tick = tick;
                last_time = time;
                engine.as_ref().unwrap().submit(None, 0, 0)?;
                continue;
            }
        }
        let nr_limit = match live.nr_resolution {
            0 => monitor_size,
            height => ((height * 16 / 9) & !1, height),
        };
        let nr_size = nr::dimensions(size.Width, size.Height, nr_limit);
        let nr_started = live.nr.then(Instant::now);
        status.nr_loading = false;
        match nr_pass.frame(program, &texture, nr_size, display, live.nr, nr_options) {
            Ok(Some(processed)) => {
                texture = processed;
                let ms = nr_started.map_or(0., |start| start.elapsed().as_secs_f64() * 1000.);
                status.nr_ms = Some(status.nr_ms.map_or(ms, |value| value * 0.85 + ms * 0.15));
                status.nr_width = nr_size.0;
                status.nr_height = nr_size.1;
                status.nr_error = None;
            }
            result => {
                status.nr_width = 0;
                status.nr_height = 0;
                status.nr_ms = None;
                status.nr_loading = live.nr && result.is_ok();
                if let Err(error) = result {
                    if status.nr_error.as_deref() != Some(error.as_str()) {
                        status.nr_error = Some(error);
                    }
                } else {
                    status.nr_error = None;
                }
            }
        }
        if first_tick == 0 {
            first_tick = tick;
        }
        let current_nr = (status.nr_height > 0).then_some((nr_size, nr_options));
        if captured > 0 && previous_nr != current_nr {
            // Do not interpolate between raw and NR images, or across a changed NR profile.
            sequence_offset += 1;
        }
        let sequence = if factor == 9 { captured as i64 + 1 } else { tick - first_tick + 1 - skipped_holds } + sequence_offset;
        engine
            .as_ref()
            .unwrap()
            .submit(Some(&texture), sequence, time)?;
        sample_times[sequence as usize & 1023] = (sequence, time);
        captured += 1;
        last_nr_request = nr_request;
        refresh_requested = false;
        previous_nr = current_nr;
        last_time = time;
        previous_tick = tick;
    }
}

fn publish(state: &(Mutex<Shared>, Condvar), request: Request, status: &Status) {
    let mut shared = state.0.lock().unwrap();
    if shared
        .request
        .is_some_and(|active| active.generation == request.generation)
    {
        shared.status = status.clone();
        let ready = status.phase == "running"
            && !status.bypassed && (status.overlay || status.preview)
            && shared.ready_generation != Some(request.generation);
        if ready {
            shared.ready_generation = Some(request.generation);
        }
        let sound = shared.sound;
        drop(shared);
        if ready {
            Cue::Ready.play(sound);
        }
    }
}

struct Apartment;
impl Apartment {
    fn enter() -> Result<Self> {
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED).map_err(message)?;
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            RoUninitialize();
        }
    }
}

// The DXGI device and the overlay are created on this thread. Present on
// the rendering thread can synchronously send a message here, including
// while a video is paused. Wait for both the worker signal and Windows.
fn wait_with_messages(event: HANDLE, timeout_ms: u32) -> Result<bool> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
    let mut remaining = timeout_ms;
    loop {
        let result = unsafe {
            MsgWaitForMultipleObjectsEx(Some(&[event]), remaining, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        if result == WAIT_OBJECT_0 {
            return Ok(true);
        }
        if result == WAIT_TIMEOUT {
            return Ok(false);
        }
        if result.0 != WAIT_OBJECT_0.0 + 1 {
            return Err(format!("Не удалось дождаться кадра. {}", windows::core::Error::from_win32()));
        }
        win::pump_messages();
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        remaining = left.as_millis().max(1) as u32;
    }
}

struct Capture {
    item: GraphicsCaptureItem,
    device: IDirect3DDevice,
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    size: SizeInt32,
    closed: Arc<AtomicBool>,
    pending: Arc<OwnedHandle>,
    arrived_token: i64,
    closed_token: i64,
}

fn open_device<T>(
    mut open: impl FnMut() -> windows::core::Result<T>,
    mut wait: impl FnMut(Duration) -> bool,
) -> Result<T> {
    let mut delays = [150, 350, 750].into_iter();
    loop {
        match open() {
            Ok(device) => return Ok(device),
            Err(e) if e.code() == windows::Win32::Graphics::Dxgi::DXGI_ERROR_NOT_FOUND => {
                if !delays.next().is_some_and(|ms| wait(Duration::from_millis(ms))) {
                    return Err("Нет доступной видеокарты NVIDIA для RTX. Подключите питание, проверьте режим графики и драйвер NVIDIA. (0x887A0002)".into());
                }
            }
            Err(e) => return Err(format!("Не удалось создать устройство D3D11 NVIDIA. {e}")),
        }
    }
}

impl Capture {
    // The projections of IsSupported/CreateFreeThreaded keep agile factory
    // pointers in process statics. Those can outlive the last WinRT apartment
    // and point into an unloaded module when a new worker starts. Acquire
    // both factories in the current apartment and drop them before leaving it.
    fn supported() -> windows::core::Result<bool> {
        let session = factory::<GraphicsCaptureSession, IGraphicsCaptureSessionStatics>()?;
        let mut supported = false;
        unsafe { (session.vtable().IsSupported)(session.as_raw(), &mut supported).ok()? };
        Ok(supported)
    }

    fn make_pool(device: &IDirect3DDevice, size: SizeInt32) -> windows::core::Result<Direct3D11CaptureFramePool> {
        let pools = factory::<Direct3D11CaptureFramePool, IDirect3D11CaptureFramePoolStatics2>()?;
        let mut raw = std::ptr::null_mut();
        unsafe {
            (pools.vtable().CreateFreeThreaded)(
                pools.as_raw(), device.as_raw(), DirectXPixelFormat::R16G16B16A16Float, 2, size, &mut raw,
            ).ok()?;
            Direct3D11CaptureFramePool::from_abi(raw)
        }
    }

    fn new(api: &EngineApi, source: SourceId, size: Option<SizeInt32>, wait: impl FnMut(Duration) -> bool) -> Result<Self> {
        Self::create(source, size, || open_device(|| api.capture_device(), wait))
    }

    fn create(source: SourceId, size: Option<SizeInt32>, device: impl FnOnce() -> Result<IDirect3DDevice>) -> Result<Self> {
        if !Self::supported().map_err(message)? {
            return Err("Windows Graphics Capture недоступен.".into());
        }
        let interop =
            factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(message)?;
        let item: GraphicsCaptureItem = unsafe {
            if source.screen {
                interop.CreateForMonitor(source.monitor())
            } else {
                interop.CreateForWindow(source.window())
            }
        }
        .map_err(message)?;
        let size = match size {
            Some(size) => size,
            None => item.Size().map_err(message)?,
        };
        if !valid_size(size) {
            return Err("Неподдерживаемый размер источника.".into());
        }
        let device = device()?;
        let pool = Self::make_pool(&device, size).map_err(message)?;
        let session = pool.CreateCaptureSession(&item).map_err(message)?;
        if session.IsBorderRequired().is_ok() {
            static BORDERLESS_ALLOWED: OnceLock<bool> = OnceLock::new();
            let allowed = BORDERLESS_ALLOWED.get_or_init(|| {
                GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)
                    .and_then(|request| request.get())
                    .is_ok_and(|status| status == AppCapabilityAccessStatus::Allowed)
            });
            if *allowed {
                let _ = session.SetIsBorderRequired(false);
            }
        }
        session.SetIsCursorCaptureEnabled(false).map_err(message)?;
        let event = unsafe { CreateEventW(None, false, false, None) }.map_err(message)?;
        let pending = Arc::new(unsafe { OwnedHandle::from_raw_handle(event.0) });
        let sender = Arc::clone(&pending);
        let arrived_token = pool
            .FrameArrived(&TypedEventHandler::new(move |_, _| {
                let _ = unsafe { SetEvent(HANDLE(sender.as_raw_handle())) };
                Ok(())
            }))
            .map_err(message)?;
        let closed = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&closed);
        let closing = Arc::clone(&pending);
        let closed_token = item
            .Closed(&TypedEventHandler::new(move |_, _| {
                flag.store(true, Ordering::Relaxed);
                let _ = unsafe { SetEvent(HANDLE(closing.as_raw_handle())) };
                Ok(())
            }))
            .map_err(message)?;
        let capture = Self {
            item,
            device,
            session,
            pool,
            size,
            closed,
            pending,
            arrived_token,
            closed_token,
        };
        capture.session.StartCapture().map_err(message)?;
        Ok(capture)
    }

    fn refresh(&mut self, source: SourceId) -> Result<()> {
        // Recreate() on the pool does not elicit a frame from a stationary
        // capture item. Keep the D3D device (and the resident NR model), but
        // give WGC a new session so we get the real current surface and QPC.
        *self = Self::create(source, Some(self.size), || Ok(self.device.clone()))?;
        Ok(())
    }

    fn wait(&self, timeout_ms: u32) -> Result<bool> {
        wait_with_messages(HANDLE(self.pending.as_raw_handle()), timeout_ms)
    }

    fn next(&self) -> Result<Option<Frame>> {
        match self.pool.TryGetNextFrame() {
            Ok(frame) => Ok(Some(Frame(frame))),
            // The Windows binding represents a successful null frame as an error with S_OK.
            Err(error) if error.code().is_ok() => Ok(None),
            Err(error) => Err(format!("Не удалось получить кадр захвата. {error}")),
        }
    }

    fn latest(&self) -> Result<Option<Frame>> {
        let Some(first) = self.next()? else {
            return Ok(None);
        };
        Ok(self.next()?.or(Some(first)))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.arrived_token);
        let _ = self.item.RemoveClosed(self.closed_token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

struct Frame(Direct3D11CaptureFrame);
impl Frame {
    fn time(&self) -> Result<i64> {
        let ticks = self.0.SystemRelativeTime().map_err(message)?.Duration;
        Ok((ticks as i128 * win::frequency() as i128 / 10_000_000) as i64)
    }
}
impl Drop for Frame {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

fn valid_size(size: SizeInt32) -> bool {
    (16..=8192).contains(&size.Width) && (16..=8192).contains(&size.Height)
}
fn message(error: windows::core::Error) -> String {
    error.to_string()
}

struct Clock {
    timer: HANDLE,
    last: i64,
    start: i64,
    input: i64,
}
impl Clock {
    fn new(input: i32) -> Result<Self> {
        let timer = unsafe {
            CreateWaitableTimerExW(None, PCWSTR::null(), 2, 0x100002)
                .or_else(|_| CreateWaitableTimerExW(None, PCWSTR::null(), 0, 0x100002))
        }
        .map_err(message)?;
        Ok(Self {
            timer,
            last: 0,
            start: win::qpc(),
            input: input.into(),
        })
    }
    fn wait(&mut self) -> Result<i64> {
        let now = win::qpc();
        let frequency = win::frequency();
        self.last = (self.last + 1).max((now - self.start) * self.input / frequency);
        let until = self.start + self.last * frequency / self.input - now;
        let delay = -(until * 10_000_000 / frequency).max(1);
        unsafe {
            SetWaitableTimer(self.timer, &delay, 0, None, None, false).map_err(message)?;
            if !wait_with_messages(self.timer, 200)? {
                return Err("Таймер захвата недоступен.".into());
            }
        }
        Ok(self.last)
    }
}
impl Drop for Clock {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.timer);
        }
    }
}

struct Automatic {
    stop: Arc<AtomicBool>,
    rate: Arc<AtomicI32>,
    observed: Arc<AtomicU64>,
    error: Arc<Mutex<Option<String>>>,
    worker: Option<JoinHandle<()>>,
}
impl Automatic {
    fn start(program: PathBuf, source: SourceId) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let rate = Arc::new(AtomicI32::new(0));
        let observed = Arc::new(AtomicU64::new(0));
        let error = Arc::new(Mutex::new(None));
        let (cancel, result) = (Arc::clone(&stop), Arc::clone(&rate));
        let (last_observation, failure) = (Arc::clone(&observed), Arc::clone(&error));
        let worker = thread::spawn(move || {
            let run = || -> Result<()> {
                let _apartment = Apartment::enter()?;
                let api = EngineApi::load(&program)?;
                let capture = Capture::new(&api, source, None, |_| false)?;
                let mut probe = None;
                let started = Instant::now();
                while !cancel.load(Ordering::Relaxed) && !capture.closed.load(Ordering::Relaxed) {
                    if started.elapsed() >= Duration::from_secs(20) {
                        return Err("Авто-FPS не определил частоту за 20 секунд. Используется 30 FPS.".into());
                    }
                    capture.wait(80)?;
                    let Some(frame) = capture.latest()? else {
                        continue;
                    };
                    if frame.0.ContentSize().map_err(message)? != capture.size {
                        return Ok(());
                    }
                    let texture =
                        engine::texture(&frame.0.Surface().map_err(message)?).map_err(message)?;
                    if probe.is_none() {
                        probe = Some(Probe::new(&texture, capture.size).map_err(message)?);
                    }
                    let probe = probe.as_mut().unwrap();
                    let measured = probe.measure(&texture, frame.time()?).map_err(message)?;
                    last_observation.store(probe.observed().to_bits(), Ordering::Relaxed);
                    if let Some(fps) = measured {
                        result.store(fps, Ordering::Relaxed);
                        return Ok(());
                    }
                }
                Ok(())
            };
            if let Err(error) = run() {
                *failure.lock().unwrap() = Some(error);
            }
        });
        Self {
            stop,
            rate,
            observed,
            error,
            worker: Some(worker),
        }
    }
}
impl Drop for Automatic {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Default)]
pub(crate) struct Metrics {
    capture: Rate,
    present: Rate,
    last_qpc: i64,
    last_pts: Option<f64>,
    late: u32,
    log: Option<File>,
    pending: Vec<u8>,
}

impl Metrics {
    pub(crate) fn read(&mut self, log: &Path, status: &mut Status, captured: u64, times: &[(i64, i64); 1024]) {
        let now = win::qpc();
        let frequency = win::frequency();
        status.capture_fps = self.capture.update(now, captured);
        if self.log.is_none() {
            self.log = File::open(log).ok();
        }
        let sample = self.log.as_mut().and_then(|file| {
            // Retain a half-written line for the next poll and read only bytes the renderer appended.
            file.read_to_end(&mut self.pending).ok()?;
            let end = self.pending.iter().rposition(|byte| *byte == b'\n')? + 1;
            let mut sample = None;
            for line in String::from_utf8_lossy(&self.pending[..end]).lines() {
                status.log_available |= line.starts_with("Panevanta native");
                status.rtx_hdr_active |= line.starts_with("NVIDIA RTX Video HDR enabled.");
                if let Some(color_space) = line.strip_prefix("Output color space ") {
                    status.hdr_output = color_space == "RGB_FULL_G2084_NONE_P2020";
                    if !status.hdr_output {
                        status.hdr_peak_nits = None;
                    }
                }
                if let Some(Ok(peak)) = line.strip_prefix("PANE_HDR_PEAK ").map(str::parse::<i32>) {
                    status.hdr_peak_nits = (status.hdr_output && status.rtx_hdr_active && peak > 0).then_some(peak);
                }
                if let Some(Ok(drops)) = line.strip_prefix("PANE_DROPS ").map(str::parse::<u64>) {
                    status.drops = status.drops.max(drops);
                }
                if let Some(value) = render_sample(line) {
                    sample = Some(value);
                }
            }
            self.pending.drain(..end);
            sample
        });
        if self.last_qpc > 0 && now - self.last_qpc > frequency * 2 {
            status.present_fps = None;
            status.latency_ms = None;
        }
        let Some((frames, time, pts, drops)) = sample else {
            return;
        };
        if now - time > frequency * 2 {
            status.present_fps = None;
            status.latency_ms = None;
            return;
        }
        if time <= self.last_qpc {
            return;
        }
        self.last_qpc = time;
        status.present_fps = self.present.update(time, frames);
        status.drops = status.drops.max(drops);
        if self.last_pts.is_some_and(|last| pts < last - 0.0001) {
            status.backward_frames += 1;
        }
        self.last_pts = Some(pts);
        let sequence = 1 + (pts * status.input as f64 + 0.001).floor() as i64;
        let age = [sequence, sequence - 1].into_iter().find_map(|seq| {
            let (stored, captured) = times[seq as usize & 1023];
            (stored == seq && captured > 0)
                .then_some((time - captured) as f64 * 1000. / frequency as f64)
        });
        status.latency_ms = age.filter(|age| (0. ..=1500.).contains(age));
        self.late = if age.is_some_and(|ms| ms >= 250.) {
            self.late + 1
        } else {
            0
        };
    }
}

fn render_sample(line: &str) -> Option<(u64, i64, f64, u64)> {
    let mut fields = line.strip_prefix("PANE_RENDER ")?.split_whitespace();
    Some((
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
    ))
}

#[derive(Default)]
struct Rate(std::collections::VecDeque<(i64, u64)>);
impl Rate {
    fn update(&mut self, time: i64, frames: u64) -> Option<f64> {
        let frequency = win::frequency();
        self.0.push_back((time, frames));
        while self.0.len() > 1 && self.0[0].0 < time - frequency * 2 {
            self.0.pop_front();
        }
        let (old_time, old_frames) = self.0[0];
        (time - old_time >= frequency).then(|| {
            frames.saturating_sub(old_frames) as f64 * frequency as f64 / (time - old_time) as f64
        })
    }
}
