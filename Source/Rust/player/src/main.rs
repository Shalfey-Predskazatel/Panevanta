#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(dead_code)]
#[path = "../../src/cadence.rs"]
mod cadence;
#[path = "../../src/capture.rs"]
mod capture;
#[path = "../../src/engine.rs"]
mod engine;
#[path = "../../src/desktop.rs"]
mod desktop;
#[path = "../../src/export.rs"]
mod export;
mod file_drop;
#[path = "../../src/nr.rs"]
mod nr;
#[path = "../../src/preview.rs"]
mod preview;
#[path = "../../src/sound.rs"]
mod sound;
#[path = "../../src/win.rs"]
mod win;
use libloading::Library;
use serde_json::{Value, json};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    path::PathBuf,
    sync::Mutex,
};
use tauri::{Manager, State, WebviewWindow};
use windows::{
    Win32::{Foundation::HWND, UI::WindowsAndMessaging::*},
    core::w,
};
include!("picker.rs");
type R<T> = Result<T, String>;
type H = *mut c_void;
#[repr(C)]
struct Event {
    id: i32,
    error: i32,
    reply: u64,
    data: H,
}
#[repr(C)]
struct End {
    reason: i32,
    error: i32,
}
#[path = "../../taskbar.rs"]
mod taskbar;
struct Core {
    buffer: Option<buffer::Buffer>,
    pending_audio: Option<(String, String)>,
    pipeline: Option<direct::Pipeline>,
    lib: Library,
    handle: usize,
    title: String,
    closed: bool,
    error: String,
    fx: bool,
    hold: Option<std::sync::mpsc::Receiver<()>>,
    resume: bool,
}
fn program() -> PathBuf {
    std::env::current_exe().unwrap().parent().unwrap().into()
}
fn c(s: &str) -> CString {
    CString::new(s).unwrap_or_default()
}
macro_rules! call{($self:expr,$name:literal,($($ty:ty),*)->$ret:ty,$($arg:expr),*)=>{unsafe{($self.lib.get::<unsafe extern "C" fn($($ty),*)->$ret>($name).unwrap())($($arg),*)}}}
mod buffer;
mod direct;
mod online;
mod stream_view;
fn close_player(app:tauri::AppHandle){
    if CLOSING.swap(true, std::sync::atomic::Ordering::AcqRel) {return;}
    // Leave the UI thread free to service DXGI and WebView messages during shutdown.
    std::thread::spawn(move ||{
        let core=app.state::<Player>().mp.lock().unwrap().take();
        drop(core);
        app.exit(0);
    });
}
static CLOSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
impl Core {
    fn h(&self) -> H {
        self.handle as H
    }
    fn check(&self, n: i32) -> R<()> {
        if n >= 0 {
            return Ok(());
        }
        let msg = call!(self,b"mpv_error_string",(i32)->*const c_char,n);
        Err(unsafe { CStr::from_ptr(msg) }.to_string_lossy().into())
    }
    fn new(surface: usize, direct_mode: bool) -> R<Self> {
        let lib = unsafe { Library::new(program().join("Player/libmpv-2.dll")) }
            .map_err(|e| e.to_string())?;
        let mut ctx = Self {
            buffer: None,
            pending_audio: None,
            lib,
            pipeline: None,
            handle: 0,
            title: format!("RTX Video Player · Видео [{}]", std::process::id()),
            closed: false,
            error: String::new(),
            fx: false,
            hold: None,
            resume: false,
        };
        let h = call!(ctx,b"mpv_create",()->H,);
        if h.is_null() {
            return Err("Ошибка запуска libmpv".into());
        }
        ctx.handle = h as usize;
        let wid = surface.to_string();
        for (k, v) in [
            ("wid", if direct_mode { "-1" } else { wid.as_str() }),
            ("config", "no"),
            ("network-timeout", "12"),
            ("load-scripts", "no"),
            ("idle", "yes"),
            ("input-default-bindings", "no"),
            ("input-vo-keyboard", "yes"),
            ("osc", "no"),
            ("hwdec", "auto"),
            ("vo", if direct_mode { "libmpv" } else { "gpu-next" }),
            ("gpu-api", "d3d11"),
            ("title", ctx.title.as_str()),
            ("keep-open", "yes"),
            ("sub-auto", "fuzzy"),
            ("audio-file-auto", "fuzzy"),
            ("alang", "ru,rus,en,eng,ja,jpn"),
            ("slang", "ru,rus,en,eng"),
            ("ytdl", "no"),
        ] {
            ctx.check(call!(ctx,b"mpv_set_option_string",(H,*const c_char,*const c_char)->i32,h,c(k).as_ptr(),c(v).as_ptr())).map_err(|e|format!("{k} · {e}"))?;
        }
        ctx.check(call!(ctx,b"mpv_initialize",(H)->i32,h))?;
        if direct_mode {
            ctx.pipeline = Some(direct::Pipeline::start(ctx.handle)?)
        }
        Ok(ctx)
    }
    fn cmd(&self, args: &[&str]) -> R<()> {
        if self.closed {
            return Err("Окно закрыто".into());
        }
        let strs: Vec<_> = args.iter().map(|s| c(s)).collect();
        let mut ptrs: Vec<_> = strs.iter().map(|x| x.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        self.check(call!(self,b"mpv_command",(H,*const *const c_char)->i32,self.h(),ptrs.as_ptr()))
    }
    fn get(&self, key: &str) -> String {
        let p = call!(self,b"mpv_get_property_string",(H,*const c_char)->*mut c_char,self.h(),c(key).as_ptr());
        if p.is_null() {
            return String::new();
        }
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        call!(self,b"mpv_free",(*mut c_void)->(),p.cast());
        s
    }
    fn poll(&mut self) {
        for _ in 0..80 {
            let ev = unsafe { &*call!(self,b"mpv_wait_event",(H,f64)->*const Event,self.h(),0.) };
            match ev.id {
                0 => break,
                1 => {
                    self.closed = true;
                    break;
                }
                7 if !ev.data.is_null() => {
                    let end = unsafe { &*ev.data.cast::<End>() };
                    if end.reason == 4 {
                        self.error = format!(
                            "Не удалось воспроизвести файл · {}",
                            self.check(end.error).err().unwrap_or_default()
                        )
                    }
                }
                8 => {
                    self.error.clear();
                    if let Some((url, name)) = self.pending_audio.take() {
                        if let Err(e) = self.cmd(&["audio-add", &url, "select", &name]) {
                            self.error = e
                        }
                    }
                }
                _ => {}
            }
        }
    }
    fn open(&mut self, p: &str, at: f64) -> R<()> {
        let file = PathBuf::from(p).canonicalize().map_err(|e| e.to_string())?;
        if !file.is_file() {
            return Err("Выберите видеофайл".into());
        }
        let name = file.to_string_lossy();
        self.cmd(&[
            "loadfile",
            name.strip_prefix(r"\\?\").unwrap_or(&name),
            "replace",
            "-1",
            &format!("start={at:.4}"),
        ])?;
        self.cmd(&["set", "pause", "no"])?;
        self.error.clear();
        Ok(())
    }
}
impl Drop for Core {
    fn drop(&mut self) {
        self.pipeline.take();
        if self.handle != 0 {
            call!(self,b"mpv_terminate_destroy",(H)->(),self.h());
        }
    }
}
static SURFACE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn surface() -> usize {
    SURFACE.load(std::sync::atomic::Ordering::Acquire)
}
#[tauri::command]
fn layout(
    window: WebviewWindow,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    crop_x: i32,
    crop_y: i32,
    view_w: i32,
    view_h: i32,
    radius: i32,
    visible: bool,
) -> R<()> {
    let root = HWND(window.hwnd().map_err(|e| e.to_string())?.0);
    let child = HWND(surface() as _);
    if child.0.is_null() {
        return Err("Область вывода недоступна".into());
    }
    let mut rect = windows::Win32::Foundation::RECT::default();
    unsafe {
        GetClientRect(root, &mut rect).map_err(|e| e.to_string())?;
        if !(1..=16384).contains(&width) || !(1..=16384).contains(&height) {
            return Err("Слишком большой размер видео".into());
        }
        let left = crop_x.clamp(0, width - 1);
        let top = crop_y.clamp(0, height - 1);
        let right = left + view_w.clamp(1, width - left);
        let bottom = top + view_h.clamp(1, height - top);
        let x = x.clamp(-left, rect.right.max(0));
        let y = y.clamp(-top, rect.bottom.max(0));
        use windows::Win32::Graphics::Gdi::*;
        let d = radius.clamp(0, 100) * 2;
        let region = if d > 0 {
            CreateRoundRectRgn(left, top, right + 1, bottom + 1, d, d)
        } else if left > 0 || top > 0 || right < width || bottom < height {
            CreateRectRgn(left, top, right, bottom)
        } else {
            HRGN::default()
        };
        if SetWindowRgn(child, Some(region), true) == 0 && !region.0.is_null() {
            let _ = DeleteObject(region.into());
        }
        SetWindowPos(
            child,
            Some(HWND_TOP),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE
                | if visible {
                    SWP_SHOWWINDOW
                } else {
                    SWP_HIDEWINDOW
                },
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}
struct Player {
    mp: Mutex<Option<Core>>,
}
#[tauri::command]
async fn display_brightness(window: WebviewWindow, level: Option<u8>) -> R<u8> {
    if window.label() != "main" || level.is_some_and(|n|n>100) {return Err("Недопустимая яркость".into())}
    tauri::async_runtime::spawn_blocking(move ||{
        use std::os::windows::process::CommandExt;
        let error="Яркость встроенного дисплея недоступна";
        let mut script=String::from("$ErrorActionPreference='Stop';$screen=Get-CimInstance -Namespace root/wmi -ClassName WmiMonitorBrightness -OperationTimeoutSec 3 | Where-Object Active | Select-Object -First 1;if(!$screen){exit 1};");
        if let Some(n)=level {
            script.push_str(&format!("$ctrl=Get-CimInstance -Namespace root/wmi -ClassName WmiMonitorBrightnessMethods -OperationTimeoutSec 3 | Where-Object InstanceName -eq $screen.InstanceName | Select-Object -First 1;$res=Invoke-CimMethod -InputObject $ctrl -MethodName WmiSetBrightness -Arguments @{{Timeout=[uint32]0;Brightness=[byte]{n}}} -OperationTimeoutSec 3;if($res.ReturnValue -ne 0){{exit 1}};Write-Output {n}"));
        }else{script.push_str("Write-Output $screen.CurrentBrightness");}
        let exe=std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or(error)?).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let output=std::process::Command::new(exe).creation_flags(0x08000000).args(["-NoProfile","-NonInteractive","-Command",&script]).output().map_err(|_|error.to_string())?;
        if !output.status.success(){return Err(error.to_string())}
        String::from_utf8_lossy(&output.stdout).trim().parse::<u8>().ok().filter(|v|*v<=100).ok_or_else(||error.to_string())
    }).await.map_err(|e|e.to_string())?
}
#[tauri::command]
async fn pick(window: WebviewWindow) -> R<Option<PathBuf>> {
    let hwnd = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
    tauri::async_runtime::spawn_blocking(move || match choose(hwnd, false) {
        Ok(p) => Ok(Some(p)),
        Err(e) if e.code().0 as u32 == 0x800704c7 => Ok(None),
        Err(e) => Err(e.to_string()),
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn control(
    window: WebviewWindow,
    action: String,
    value: String,
    settings: Option<capture::Settings>,
) -> R<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let player = window.state::<Player>();
        run_control(player, window.clone(), action, value, settings)
    })
    .await
    .map_err(|e| e.to_string())?
}
fn run_control(
    player: State<Player>,
    window: WebviewWindow,
    action: String,
    value: String,
    settings: Option<capture::Settings>,
) -> R<Value> {
    if window.label() != "main" {
        return Err("Нет доступа".into());
    }

    if action == "cache_count" {
        return Ok(json!(buffer::clean(false)?));
    }
    if action == "exit_keep" || action == "exit_delete" || action == "purge" {
        let mut guard = player.mp.lock().unwrap();
        if action != "purge" || guard.as_ref().is_some_and(|mp| mp.buffer.is_some()) {
            drop(guard.take());
        }
        drop(guard);
        if action != "exit_keep" {
            buffer::clean(true)?;
        }
        if action != "purge" {
            CLOSING.store(true, std::sync::atomic::Ordering::Release);
            window.app_handle().exit(0);
        }
        return Ok(Value::Null);
    }

    if action == "cue" {
        match value.as_str() {
            "hover" => sound::Cue::Hover,
            "full" => sound::Cue::FullPanel,
            "theme" => sound::Cue::Theme,
            "on" => sound::Cue::EffectOn,
            "off" => sound::Cue::EffectOff,
            "expand" => sound::Cue::ExpandDetails,
            "collapse" => sound::Cue::CollapseDetails,
            "keys" => sound::Cue::Hotkey,
            "stats" => sound::Cue::TelemetryOn,
            "play" => sound::Cue::Start,
            "pause" => sound::Cue::Stop,
            "sound" => sound::Cue::SoundOff,
            "min" => sound::Cue::Minimize,
            "max" => sound::Cue::Maximize,
            _ => sound::Cue::Select,
        }
        .play(true);
        return Ok(Value::Null);
    }
    if action == "lights" {
        let Ok(guard) = player.mp.try_lock() else {
            return Ok(Value::Null);
        };
        return Ok(json!(
            guard.as_ref().and_then(|mp| mp.pipeline.as_ref()).map(|p| p
                .status
                .lock()
                .unwrap()
                .colors)
        ));
    }
    if action == "skip_repeats" {
        direct::SKIP_REPEATS.store(value == "true", std::sync::atomic::Ordering::Relaxed);
        return Ok(Value::Null);
    }
    if action == "ambient" {
        direct::AMBIENT.store(value == "true", std::sync::atomic::Ordering::Relaxed);
        return Ok(Value::Null);
    }
    if action == "fullscreen" {
        if value=="true" && !window.is_focused().unwrap_or(false) { return Err("Плеер сейчас не активен".into()); }
        window
            .set_fullscreen(value == "true")
            .map_err(|e| e.to_string())?;
        return Ok(Value::Null);
    }
    if action == "init" {
        if testing() && std::env::args().nth(3).as_deref() == Some("link") {
            return Ok(json!({"testing":true,"url":std::env::args().nth(2)}));
        }
        return Ok(json!({"testing":testing(),"path":std::env::args()
                .nth(if testing() { 2 } else { 1 })
                .filter(|s| PathBuf::from(s).is_file())}));
    }
    let mut guard = player.mp.lock().unwrap();
    if CLOSING.load(std::sync::atomic::Ordering::Acquire){return Ok(Value::Null)}
    if matches!(action.as_str(), "open" | "online") && guard.is_none() {
        let core = Core::new(surface(), true).or_else(|err| {
            let _ = std::fs::write(std::env::temp_dir().join("panevanta-d3d11-error.txt"), err);
            Core::new(surface(), false)
        })?;
        if testing() {
            core.cmd(&["set", "mute", "yes"])?
        }
        *guard = Some(core)
    }
    let Some(mp) = guard.as_mut() else {
        return Ok(Value::Null);
    };
    mp.poll();
    if mp.closed {
        guard.take();
        return Ok(Value::Null);
    }
    match action.as_str() {
        "buffer_start" => {
            if mp.buffer.is_some() {
                return Err("Буфер уже запущен".into());
            }
            let settings = settings.ok_or("Нет профиля")?.validated()?;
            let b = buffer::Buffer::start(mp, settings)?;
            mp.cmd(&["set", "pause", "yes"])?;
            mp.hold = None;
            mp.resume = false;
            mp.fx = false;
            if let Some(p) = &mp.pipeline {
                p.configure(None, 24., (0, 0));
            }
            let _ = mp.cmd(&["set", "video-timing-offset", "0"]);
            mp.buffer = Some(b)
        }
        "buffer_stop" => {
            if let Some(b) = mp.buffer.take() {
                let t = mp.get("time-pos");
                let original = b.source.clone();
                drop(b);
                mp.open(&original, t.parse().unwrap_or(0.))?;
            }
        }
        "online" => {
            let v: Value = serde_json::from_str(&value).map_err(|e| e.to_string())?;
            let video = v["video"].as_str().ok_or("Нет потока")?;
            online::http(video)?;
            let audio = v["audio"].as_str();
            if let Some(a) = audio {
                online::http(a)?;
            }
            mp.buffer.take();
            mp.hold = None;
            mp.resume = false;
            mp.fx = false;
            if let Some(p) = &mp.pipeline {
                p.configure(None, 24., (0, 0));
            }
            let _ = mp.cmd(&["set", "video-timing-offset", "0"]);
            let agent = v["agent"]
                .as_str()
                .filter(|a| {
                    !a.is_empty() && a.len() < 512 && a.bytes().all(|b| (32..127).contains(&b))
                })
                .unwrap_or(concat!("RTX Video Player/",env!("CARGO_PKG_VERSION")));
            mp.cmd(&["set", "user-agent", agent])?;
            let referer = v["referer"]
                .as_str()
                .and_then(|s| online::http(s).ok())
                .map(|u| format!("{}/", u.origin().ascii_serialization()))
                .unwrap_or_default();
            mp.cmd(&["set", "referrer", &referer])?;
            mp.pending_audio = audio.map(|s| {
                (
                    s.to_owned(),
                    v["choices"]["voice"]["active"]
                        .as_str()
                        .unwrap_or("Онлайн")
                        .chars()
                        .take(100)
                        .collect(),
                )
            });
            let start = v["start"].as_f64().unwrap_or(0.).max(0.);
            mp.cmd(&["loadfile", video, "replace", "-1", &{
                let mut opts = format!("start={start:.3}");
                if v["provider"].is_string() {
                    opts.push_str(
                        ",hr-seek=no,cache-pause-wait=0.5,demuxer-max-back-bytes=67108864",
                    );
                }
                if v["multi_video"] == true && v["height"].is_number() {
                    if let Some(index) = v["sizes"]
                        .as_array()
                        .and_then(|a| a.iter().position(|s| s == &v["height"]))
                    {
                        opts.push_str(&format!(",vid={}", index + 1));
                    }
                }
                opts
            }])?;
            mp.cmd(&[
                "set",
                "pause",
                if v["paused"] == true { "yes" } else { "no" },
            ])?;
            mp.error.clear()
        }
        "open" => {
            mp.buffer.take();
            mp.pending_audio = None;
            mp.hold = None;
            mp.resume = false;
            let _ = mp.cmd(&["set", "video-timing-offset", "0"]);
            if let Some(p) = &mp.pipeline {
                p.configure(None, 24., (0, 0));
            }
            mp.fx = false;
            let _ = mp.cmd(&["set", "referrer", ""]);
            mp.open(&value, 0.)?
        }
        "pause" if mp.buffer.as_ref().is_some_and(|b| b.blocked()) => {}
        "pause" if mp.hold.is_some() => {
            mp.resume = !mp.resume;
        }
        "pause" if mp.get("eof-reached") == "yes" => {
            mp.cmd(&["seek", "0", "absolute"])?;
            mp.cmd(&["set", "pause", "no"])?
        }
        "color_mode" => {
            let vivid = value == "vivid";
            mp.cmd(&["set", "saturation", if vivid { "18" } else { "0" }])?;
            mp.cmd(&["set", "contrast", if vivid { "6" } else { "0" }])?;
        }
        "online_voice" | "online_sub" => {
            let sub = action == "online_sub";
            let voice: Value = serde_json::from_str(&value).map_err(|e| e.to_string())?;
            let url = voice["url"].as_str().ok_or("Нет дорожки")?;
            online::http(url)?;
            let name = voice["name"].as_str().unwrap_or("Озвучка");
            let count = mp
                .get("track-list/count")
                .parse::<usize>()
                .unwrap_or(0)
                .min(512);
            let matched =
                (0..count).find(|i| mp.get(&format!("track-list/{i}/external-filename")) == url);
            if let Some(i) = matched {
                let id = mp.get(&format!("track-list/{i}/id"));
                mp.cmd(&["set", if sub { "sid" } else { "aid" }, &id])?;
            } else {
                mp.cmd(&[
                    if sub { "sub-add" } else { "audio-add" },
                    url,
                    "select",
                    name,
                    voice["language"].as_str().unwrap_or(""),
                ])?;
            }
        }
        "tracks" => {
            let mut list = Vec::new();
            for i in 0..mp
                .get("track-list/count")
                .parse::<usize>()
                .unwrap_or(0)
                .min(512)
            {
                let field = |name: &str| mp.get(&format!("track-list/{i}/{name}"));
                let kind = field("type");
                if kind == "audio" || kind == "sub" || kind == "video" {
                    list.push(json!({"height":field("demux-h"),"selected":field("selected"),"kind":kind,"id":field("id"),"title":field("title"),"lang":field("lang"),"codec":field("codec")}))
                }
            }
            return Ok(json!(list));
        }
        "vid" | "aid" | "sid" => mp.cmd(&["set", &action, &value])?,
        "mute_set" => mp.cmd(&["set", "mute", &value])?,
        "pause" | "mute" => mp.cmd(&["cycle", &action])?,
        "online_seek" => {
            mp.cmd(&["seek", &value, "absolute+keyframes"])?;
            if let Some(p) = &mp.pipeline {
                p.refresh()
            }
        }
        "seek" => {
            if let Some(mut b) = mp.buffer.take() {
                let result = b.seek(mp, value.parse().unwrap_or(0.));
                mp.buffer = Some(b);
                result?
            } else {
                mp.cmd(&["seek", &value, "absolute+exact"])?;
            }
            if let Some(p) = &mp.pipeline {
                p.refresh()
            }
        }
        "volume" | "speed" => mp.cmd(&["set", &action, &value])?,
        "off" => {
            let _ = mp.cmd(&["set", "video-timing-offset", "0"]);
            mp.error.clear();
            if let Some(p) = &mp.pipeline {
                mp.hold = Some(p.configure(None, 24., (0, 0)));
            }
            mp.fx = false
        }
        "apply" => {
            let mut s = settings.ok_or("Нет настроек")?.validated()?;
            s.streamer = false;
            let p = mp
                .pipeline
                .as_ref()
                .ok_or("Прямой вывод D3D11 недоступен. Оставлено обычное воспроизведение.")?;
            if mp.get("width").is_empty() {
                return Err("Дождитесь открытия видео".into());
            }
            let fps: f64 = mp.get("container-fps").parse().unwrap_or(24.);
            if !s.sr && !s.nr && !s.hdr && s.multiplier == 1 {
                return Err("Выберите эффект".into());
            }
            let offset = if s.multiplier != 1 {
                (1.0_f64 / fps.max(1.0)).min(0.10)
            } else {
                0.
            };
            let _ = mp.cmd(&["set", "video-timing-offset", &offset.to_string()]);
            if mp.hold.is_none() || mp.get("pause") != "yes" {
                mp.resume = mp.get("pause") != "yes";
                if mp.resume {
                    mp.cmd(&["set", "pause", "yes"])?;
                }
            }
            let extents = (
                mp.get("dwidth").parse().unwrap_or(0),
                mp.get("dheight").parse().unwrap_or(0),
            );
            mp.hold = Some(p.configure(Some(s), fps, extents));
            mp.fx = true;
            mp.error.clear()
        }
        "status" => {
            let mut cache = Value::Null;
            if let Some(mut b) = mp.buffer.take() {
                let result = b.tick(mp);
                mp.buffer = Some(b);
                cache = result?;
            }
            if testing() && !cache.is_null() {
                let _ = std::fs::write(program().join("buffer-test.json"), cache.to_string());
            }
            if mp.hold.as_ref().is_some_and(|rx| {
                !matches!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty))
            }) {
                mp.hold = None;
                if mp.resume {
                    mp.cmd(&["set", "pause", "no"])?;
                    mp.resume = false;
                }
            }
            let st = mp
                .pipeline
                .as_ref()
                .map(|p| p.status.lock().unwrap().clone())
                .unwrap_or_default();
            if mp.hold.is_none() && !st.error.is_empty() {
                mp.error = st.error.clone();
                mp.fx = false;
            }
            let phase = if mp.hold.is_some() {
                "starting"
            } else if st.active {
                "running"
            } else if mp.fx {
                "starting"
            } else {
                "idle"
            };
            if testing() {
                let t = mp.get("time-pos").parse::<f64>().unwrap_or_default();
                let mut rect = windows::Win32::Foundation::RECT::default();
                unsafe {
                    let _ = GetWindowRect(HWND(surface() as _), &mut rect);
                }
                let _ = std::fs::write(
                    program().join("player-test.txt"),
                    format!(
                        "{t} {} {} {} {} {}x{} {:?} {:?} {:?} {}",
                        mp.get("filename"),
                        mp.get("hwdec-current"),
                        phase,
                        st.message,
                        st.width,
                        st.height,
                        rect,
                        st.frames,
                        (
                            st.fps,
                            st.output,
                            mp.get("avsync"),
                            st.hdr,
                            st.colors,
                            st.duplicates,
                            mp.get("aid"),
                            mp.get("sid"),
                            mp.get("audio-codec-name")
                        ),
                        mp.error
                    ),
                );
            }
            return Ok(
                json!({"cache":cache,"seeking":mp.get("seeking"),"name":mp.get("filename"),"time":mp.get("time-pos"),"duration":mp.get("duration"),"ended":mp.get("eof-reached")=="yes","paused":if mp.hold.is_some()&&mp.resume{"no".to_string()}else{mp.get("pause")},"volume":mp.get("volume"),"mute":mp.get("mute"),"speed":mp.get("speed"),"audio":mp.get("aid"),"sub":mp.get("sid"),"width":mp.get("dwidth"),"height":mp.get("dheight"),"codec":mp.get("video-codec"),"hw":mp.get("hwdec-current"),"fx":mp.fx,"phase":phase,"message":st.message,"sourceFps":mp.get("container-fps"),"drops":mp.get("decoder-frame-drop-count"),"sync":mp.get("avsync"),"duplicates":st.duplicates,"inputFps":st.fps,"fps":st.output,"hdr":st.hdr,"error":mp.error}),
            );
        }
        _ => return Err("Неизвестное действие".into()),
    }
    Ok(Value::Null)
}
fn testing() -> bool {
    std::env::args().nth(1).as_deref() == Some("--test-player")
}
fn main() {
    if std::env::args_os().nth(1).is_some_and(|a|a=="--export-worker"){return export::worker();}
    desktop::configure_webview(&program());
    tauri::Builder::default()
        .manage(Player {
            mp: Mutex::new(None),
        })
        .setup(|app| {
            let w = app.get_webview_window("main").unwrap();
            w.set_icon(tauri::image::Image::new_owned(include_bytes!("../icons/mark64.rgba").to_vec(),64,64))?;
            let root = HWND(w.hwnd()?.0);taskbar::install(root);
            let child = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!("RTX Video Player"),
                    WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                    0,
                    0,
                    32,
                    32,
                    Some(root),
                    None,
                    None,
                    None,
                )?
            };
            file_drop::register(child,w.clone())?;
            SURFACE.store(child.0 as usize, std::sync::atomic::Ordering::Release);

            if testing() {
                let app = app.handle().clone();
                std::thread::spawn(move || {
                    for _ in 0..150 {
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        let p=app.state::<Player>();
                        let guard=p.mp.lock().unwrap();
                        if guard.as_ref().and_then(|mp|mp.pipeline.as_ref()).is_some_and(|p|p.status.lock().unwrap().frames>=20){break}
                    }
                    if let Some(w) = app.get_webview_window("main") {
                        let _ =
                            w.eval(if std::env::args().nth(3).as_deref()==Some("buffer"){"document.querySelector('.cache-start').click()"}else{"document.querySelector('.mode button:nth-child(2)').click()"}); 
if let Some(mode @ ("skip"|"all"|"nrseek"))=std::env::args().nth(3).as_deref(){
    std::thread::sleep(std::time::Duration::from_secs(3));
    direct::SKIP_REPEATS.store(mode!="all",std::sync::atomic::Ordering::Relaxed);
    if mode=="nrseek" {let _=w.eval("document.querySelectorAll('.row[role=switch]')[3].click()");std::thread::sleep(std::time::Duration::from_secs(5));let _=w.eval("document.querySelector('.play').click()");std::thread::sleep(std::time::Duration::from_secs(1));let _=w.eval("document.querySelector('.play').click()");}
    let _=w.eval("const v=document.querySelector('input[aria-label=Позиция]');Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(v,'29');v.dispatchEvent(new Event('input',{bubbles:true}));v.dispatchEvent(new KeyboardEvent('keyup',{code:'ArrowRight',bubbles:true}))");
    std::thread::sleep(std::time::Duration::from_secs(9));
}
if std::env::args().nth(3).as_deref()==Some("features"){
let _=w.eval(r#"setTimeout(()=>{document.querySelector('header button').click();document.querySelector('.mix button').click()},900);setTimeout(()=>document.querySelectorAll('.options>button')[1]?.click(),2400);setTimeout(()=>document.querySelectorAll('.mix button')[1].click(),3300);setTimeout(()=>document.querySelectorAll('.options>button')[1]?.click(),4600)"#);
}
                    }
                    std::thread::sleep(std::time::Duration::from_secs(9));
                    if let Some(w)=app.get_webview_window("main"){
                      if let Some(target)=std::env::args().nth(3) {
                       let _=std::fs::copy(program().join("player-test.txt"),program().join("direct-first.txt"));
                       let _=std::fs::copy(std::env::temp_dir().join(format!("panevanta-player-{}.log",std::process::id())),program().join("direct-first.log"));
                       match target.as_str(){
                         "min"=>{let _=w.minimize();std::thread::sleep(std::time::Duration::from_secs(3));let _=w.unminimize();}
                         "nr"=>{let _=w.eval("document.querySelectorAll('.row[role=switch]')[3].click()");}
                         "hdr"=>{let _=w.eval("document.querySelectorAll('.row')[2].click()");}
                         "colors"=>{for _ in 0..5 {
    let _=w.eval("document.querySelector('.color-mode').click()");
    std::thread::sleep(std::time::Duration::from_millis(1700));
    let p=app.state::<Player>();if let Some(mp)=p.mp.lock().unwrap().as_ref(){use std::io::Write; if let Ok(mut f)=std::fs::OpenOptions::new().create(true).append(true).open(program().join("colors-test.txt")){let _=writeln!(f,"{} {} {} {}",mp.get("time-pos"),mp.get("saturation"),mp.get("contrast"),mp.get("pause"));}}
}}
                         "skip"|"all"|"nrseek"|"buffer"|"link"=>{},
                         "drop"=>{if let Some(path)=std::env::args().nth(4){use tauri::Emitter;let _=w.emit("video-file-drop",path);}},
                         "volume"=>{let _=w.eval(r#"
 const btn=document.querySelector('.color-mode'),icon=btn.querySelector('svg');
 const center=icon.getBoundingClientRect().left-btn.getBoundingClientRect().left < btn.clientWidth*.4;
 document.querySelector('.transport button:last-child').click();
 setTimeout(()=>{
 const v=document.querySelector('.cinema-volume input');
 if(center && v && v.getBoundingClientRect().width>=45 && v.getBoundingClientRect().bottom<=innerHeight){
 Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(v,'37');
 v.dispatchEvent(new Event('input',{bubbles:true}));
 }
 },1350);
 "#); }
                         "autozoom"=>{let _=w.eval("document.querySelector('.auto-screen').click()");}
                         "crop"=>{let _=w.eval("document.querySelector('.fit-mode').click();document.querySelector('.transport button:last-child').click()");}
                         "full"|"features"|"return"=>{let _=w.eval("document.querySelector('.transport button:last-child').click()");if target=="return"{std::thread::sleep(std::time::Duration::from_secs(4));let _=w.eval("document.querySelector('.transport button:last-child').click()");}}
                         _=>{let _=w.eval("document.querySelector('.mode button').click()");}
                       }
                       std::thread::sleep(std::time::Duration::from_secs(9));
                      }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(350));
                    if std::env::args().nth(3).as_deref()==Some("volume"){let p=app.state::<Player>();if let Some(mp)=p.mp.lock().unwrap().as_ref(){let _=std::fs::write(program().join("volume-test.txt"),mp.get("volume"));}}
                    close_player(app);
                });
            }
            win::guard_panel(HWND(w.hwnd()?.0));
            win::allow_main_visible(true);
            Ok(())
        })
        .on_webview_event(|view,event|{
          if let tauri::WebviewEvent::DragDrop(tauri::DragDropEvent::Drop{paths,..})=event{
            if let Some(file)=paths.iter().find(|p|p.is_file()){use tauri::Emitter;let _=view.emit("video-file-drop",file);}
          }
        })
        .on_window_event(|window,event|{
          if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop{paths,..})=event{
            if let Some(file)=paths.iter().find(|p|p.is_file()){use tauri::Emitter;let _=window.emit("video-file-drop",file);}
          }
          if window.label()=="main" && matches!(event,tauri::WindowEvent::Focused(false)) {
            // Never bring the player forward while the OS is switching tasks.
            if let Ok(hwnd)=window.hwnd(){unsafe{
                let root=HWND(hwnd.0);
                if GetWindowLongPtrW(root,GWL_EXSTYLE) & WS_EX_TOPMOST.0 as isize != 0 {
                    let _=SetWindowPos(root,Some(HWND_NOTOPMOST),0,0,0,0,SWP_NOACTIVATE|SWP_NOMOVE|SWP_NOSIZE);
                }
            }}
          }
          if window.label()=="main"&&matches!(event,tauri::WindowEvent::Destroyed){unsafe{let _=windows::Win32::System::Ole::RevokeDragDrop(HWND(surface() as _));}}
          if let tauri::WindowEvent::CloseRequested{api,..}=event{
            if window.label()=="main"{
              api.prevent_close();
              if CLOSING.load(std::sync::atomic::Ordering::Acquire){return;}
              if buffer::clean(false).unwrap_or(0)>0{
                if let Some(w)=window.app_handle().get_webview_window("main"){let _=w.eval("window.dispatchEvent(new Event('buffer-close'))");}
              }else{
                let _=window.hide();
                close_player(window.app_handle().clone());
              }
            }
          }
        })
        .invoke_handler(tauri::generate_handler![desktop::open_boosty,control, display_brightness, pick, layout,online::resolve_video])
        .build(tauri::generate_context!())
        .unwrap()
        .run(|app, e| {
            if matches!(e, tauri::RunEvent::Exit) {
                let p = app.state::<Player>();

                p.mp.lock().unwrap().take();
            }
        });
}
