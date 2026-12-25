use crate::{
    capture::Settings,
    engine::{EngineApi, Parameters},
    nr,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use windows::{
    Win32::{
        Foundation::HWND,
        Graphics::{Direct3D11::*, Dxgi::Common::*},
        System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess,
    },
    core::Interface,
};
type R<T> = Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    input: PathBuf,
    folder: PathBuf,
    format: String,
    container: String,
    height: u32,
    fps: u32,
    quality: u32,
    settings: Settings,
    #[serde(default)]
    fast: bool,
    #[serde(default)]
    skip_repeats: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    queue: Vec<Job>,
    #[serde(default)]
    completed: usize,
}
#[derive(Serialize, Deserialize)]
struct Info {
    width: u32,
    height: u32,
    photo: bool,
    rate: f64,
    duration: f64,
    offset: f64,
    hdr: bool,
    codec: String,
    ratio: f64,
}
fn command(program: &Path, name: &str) -> Command {
    let mut c = Command::new(crate::desktop::dependencies(program).join("FFmpeg").join(name));
    c.creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stderr(Stdio::piped());
    c
}
fn input(c: &mut Command, path: &Path) -> R<()> {
    if !path.is_absolute() || !path.is_file() {
        return Err("Выберите локальный файл.".into());
    }
    c.args(["-protocol_whitelist", "file,pipe", "-i"]).arg(path);
    Ok(())
}
fn inspect(program: &Path, path: &Path) -> R<Info> {
    let mut c = command(program, "ffprobe.exe");
    c.args([
        "-v",
        "error",
        "-select_streams",
        "V:0",
        "-show_streams",
        "-show_format",
        "-of",
        "json",
    ]);
    input(&mut c, path)?;
    let o = c.output().map_err(err)?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).into_owned());
    }
    let j: Value = serde_json::from_slice(&o.stdout).map_err(err)?;
    let v = &j["streams"][0];
    let mut w = v["width"].as_u64().unwrap_or(0) as u32;
    let mut h = v["height"].as_u64().unwrap_or(0) as u32;
    if w == 0 || h == 0 {
        return Err("В файле нет изображения.".into());
    }
    let frac = |s: &Value| {
        s.as_str()
            .and_then(|v| v.split_once(['/', ':']))
            .and_then(|(a, b)| Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?))
            .filter(|n| n.is_finite() && *n > 0.)
    };
    let mut ratio = w as f64 * frac(&v["sample_aspect_ratio"]).unwrap_or(1.) / h as f64;
    if v["side_data_list"].as_array().is_some_and(|list| {
        list.iter()
            .any(|s| s["rotation"].as_i64().unwrap_or(0) % 180 != 0)
    }) {
        std::mem::swap(&mut w, &mut h);
        ratio = 1. / ratio
    }
    let number = |v: &Value| v.as_str().and_then(|s| s.parse::<f64>().ok());
    let duration = number(&v["duration"])
        .or_else(|| number(&j["format"]["duration"]))
        .unwrap_or(0.);
    let photo = v["nb_frames"] == "1"
        || (duration <= 0.
            && matches!(
                v["codec_name"].as_str(),
                Some(
                    "png"
                        | "mjpeg"
                        | "webp"
                        | "tiff"
                        | "bmp"
                        | "av1"
                        | "jpeg2000"
                        | "jpegls"
                        | "exr"
                        | "jpegxl"
                        | "hevc"
                        | "targa"
                        | "dpx"
                        | "ppm"
                        | "gif"
                )
            ));
    let rate = frac(&v["avg_frame_rate"])
        .or_else(|| frac(&v["r_frame_rate"]))
        .unwrap_or(25.);
    Ok(Info {
        width: w,
        height: h,
        ratio,
        photo,
        rate,
        duration,
        offset: (number(&v["start_time"]).unwrap_or(0.)
            - number(&j["format"]["start_time"]).unwrap_or(0.))
        .max(0.),
        hdr: matches!(
            v["color_transfer"].as_str(),
            Some("smpte2084" | "arib-std-b67")
        ),
        codec: v["codec_name"].as_str().unwrap_or("").into(),
    })
}
struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Guard {
    fn finish(&mut self) -> R<()> {
        let status = loop {
            if CANCEL.load(Ordering::Acquire) {
                return Err("Экспорт отменён".into());
            }
            if let Some(code) = self.0.try_wait().map_err(err)? {
                break code;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        };
        if !status.success() {
            return Err(format!("FFmpeg {status}"));
        }
        Ok(())
    }
}
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
static ORDINAL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
static JOBS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
static CURRENT: Mutex<String> = Mutex::new(String::new());
static SPEED: Mutex<Option<(Instant, u64)>> = Mutex::new(None);
fn report(n: u64, total: u64, stage: &str) {
    let mut marker = SPEED.lock().unwrap();
    let fps = if stage == "Обработка" {
        let (since, first) = marker.get_or_insert_with(|| (Instant::now(), n));
        let seconds = since.elapsed().as_secs_f64();
        if seconds >= 0.7 {
            Some(((n - *first) as f64 / seconds).round() as u64)
        } else {
            None
        }
    } else {
        None
    };
    println!(
        "{}",
        json!({"frames":n,"total":total,"stage":stage,"speed":fps,"index":ORDINAL.load(Ordering::Relaxed),"count":JOBS.load(Ordering::Relaxed),"file":CURRENT.lock().unwrap().clone()})
    );
}
// Long holds keep their original timing. Interpolate only the tail before movement.
fn interval(gap: u64, available: u64, limit: u64, enabled: bool) -> i32 {
    if !enabled {
        return 1;
    }
    gap.min(available).min(limit).max(1) as i32
}

#[cfg(test)]
#[test]
fn animation_resume() {
    assert_eq!(interval(10, 10, 15, true), 10);
    assert_eq!(interval(3600, 5, 8, true), 5);
    assert_eq!(interval(3600, 5, 8, false), 1);
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetThreadExecutionState(flags: u32) -> u32;
}
struct Awake;
impl Drop for Awake {
    fn drop(&mut self) {
        unsafe {
            SetThreadExecutionState(0x80000000);
        }
    }
}
fn run(program: &Path, j: Job) -> R<PathBuf> {
    let _awake = (unsafe { SetThreadExecutionState(0x80000001) } != 0).then_some(Awake);
    let meta = inspect(program, &j.input)?;
    let streaming = std::env::var_os("PANE_PLAYER_CACHE").is_some();
    let previous = if streaming { None } else { saved()? };
    let restoring = previous.is_some();
    let mut checkpoint = match previous {
        Some(s) => {
            if serde_json::to_value(&s.job).map_err(err)?
                != serde_json::to_value(&j).map_err(err)?
                || stamp(&j.input)? != s.stamp
            {
                return Err("Изменился исходный файл или настройки".into());
            }
            for &(id, _, size) in &s.parts {
                if fs::metadata(j.folder.join(part(id))).map_err(err)?.len() != size {
                    return Err("Повреждён сохранённый фрагмент".into());
                }
            }
            s
        }
        None => Saved {
            job: j.clone(),
            stamp: stamp(&j.input)?,
            frames: 0,
            total: 0,
            anchor: 0,
            parts: vec![],
        },
    };
    let resume = checkpoint.frames > 0;
    let s = j.settings.normalized();
    let photo = meta.photo;
    let fmt = j.format.as_str();
    let ext = if photo {
        match fmt {
            "jpg" | "png" | "webp" | "tiff" | "bmp" | "avif" => fmt,
            _ => return Err("Нужен формат фотографии".into()),
        }
    } else {
        if !matches!(fmt, "av1" | "hevc" | "h264") {
            return Err("Выберите видеокодек".into());
        }
        match j.container.as_str() {
            "mkv" | "mp4" => j.container.as_str(),
            _ => return Err("Выберите контейнер".into()),
        }
    };
    if s.hdr && !matches!(fmt, "hevc" | "av1" | "avif") {
        return Err("Для HDR выберите HEVC, AV1 или AVIF.".into());
    }
    if meta.hdr && s.hdr {
        return Err("Источник уже HDR. Отключите RTX HDR для экспорта в SDR.".into());
    }
    if !matches!(j.fps, 0 | 30 | 48 | 50 | 60 | 90 | 120)
        || j.quality > 2
        || j.height > 4320
        || (!photo && meta.rate > 240.)
    {
        return Err("Проверьте частоту, размер и качество".into());
    }
    let vfg = !photo && j.fps > 0;
    if vfg && (j.fps as f64) < meta.rate {
        return Err("Для генерации выберите частоту не ниже исходной.".into());
    }
    let rate = if vfg { j.fps as f64 } else { meta.rate };
    let even = |x: f64| ((x / 2.).round() as u32).saturating_mul(2);
    let mut h = if j.height == 0 {
        meta.height
    } else if meta.ratio < 1. {
        even(j.height as f64 / meta.ratio)
    } else {
        j.height
    };
    let mut w = if photo && j.height == 0 {
        meta.width
    } else {
        even(meta.ratio * h as f64)
    };
    if !photo {
        w &= !1;
        h &= !1
    }
    if w < 16 || h < 16 || w > 8192 || h > 8192 || w as u64 * h as u64 > 34000000 {
        return Err("Выберите размер до 8192 пикселей по стороне и до 34 Мп.".into());
    }
    if !j.folder.is_absolute() || !j.folder.is_dir() {
        return Err("Нет папки для сохранения".into());
    }
    let stem = j.input.file_stem().unwrap().to_string_lossy();
    let limit = match h {
        0..=1080 => 900,
        1081..=1440 => 1080,
        _ => 1440,
    };
    let limit = if !s.sr && !s.nr {
        limit.min(meta.height.max(360).next_multiple_of(2))
    } else {
        limit
    };
    let (tw, th) = if j.fast && vfg && h > limit {
        (even(w as f64 * limit as f64 / h as f64).max(16), limit)
    } else {
        (w, h)
    };
    let (iw, ih) = if s.sr {
        let k = (tw as f64 / meta.width as f64)
            .max(th as f64 / meta.height as f64)
            .clamp(1.01, 2.);
        (even(tw as f64 / k).max(16), even(th as f64 / k).max(16))
    } else {
        (tw, th)
    };
    let dec = |x: f64| {
        format!("{x:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    };
    let mut labels = vec![
        format!("{w}x{h}"),
        format!("{}fps", dec(rate)),
        fmt.to_uppercase(),
    ];
    if vfg {
        labels.push(format!(
            "VFG x{}{}",
            dec(rate / meta.rate),
            if j.fast { " Fast" } else { "" }
        ))
    }
    if s.sr {
        labels.push(format!("SR x{}", dec(tw as f64 / iw as f64)))
    }
    if s.hdr {
        labels.push("HDR".into())
    }
    if s.nr {
        labels.push(format!("DLSS5 NR {}x", s.nr_passes))
    }
    let tag = if photo {
        String::new()
    } else {
        format!(" [{}]", labels.join(" "))
    };
    let mut stem = stem.into_owned();
    // Leave space for the suffix, the collision counter and the extension.
    let suffix = " — RTX Screen Enhancer";
    let reserved = suffix.encode_utf16().count() + " (9999).".len() + ext.len();
    while stem.encode_utf16().count() + tag.encode_utf16().count() + reserved > 255 && !stem.is_empty() {
        stem.pop();
    }
    let dest = (1..10000)
        .map(|i| {
            j.folder.join(format!(
                "{stem}{suffix}{}{tag}.{ext}",
                if i == 1 {
                    String::new()
                } else {
                    format!(" ({i})")
                }
            ))
        })
        .find(|p| !p.exists())
        .ok_or("Не найдено свободное имя")?;
    let tmp = j.folder.join(format!(
        ".panevanta-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&tmp).map_err(err)?;
    let _scratch = Scratch(tmp.clone());
    let result = if streaming {
        j.folder.join("watch.mkv")
    } else {
        tmp.join(format!("result.{ext}"))
    };

    let log = tmp.join("ffmpeg.log");
    let errors = || {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .map_err(err)
    };
    let mut paused = false;
    let mut encode = || -> R<()> {
        let total = if photo {
            1
        } else {
            (meta.duration * rate).round() as u64
        };
        report(
            checkpoint.frames,
            total,
            if resume {
                "Восстановление позиции"
            } else {
                "Подготовка NVIDIA"
            },
        );
        let api = EngineApi::load(program)?;
        let device = api.capture_device().map_err(err)?;
        let dxgi: IDirect3DDxgiInterfaceAccess = device.cast().map_err(err)?;
        let dev: ID3D11Device = unsafe { dxgi.GetInterface().map_err(err)? };
        let ctx = unsafe { dev.GetImmediateContext().map_err(err)? };
        let mut tex = None;
        unsafe {
            dev.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: iw,
                    Height: ih,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut tex),
            )
            .map_err(err)?
        }
        let tex = tex.unwrap();
        let limit = if s.nr_resolution == 0 {
            (iw as i32, ih as i32)
        } else {
            (s.nr_resolution * 16 / 9, s.nr_resolution)
        };
        let mut pass = if s.nr {
            Some(nr::Pass::new(
                program,
                &tex,
                nr::dimensions(iw as i32, ih as i32, limit),
                1.,
                false,
            )?)
        } else {
            None
        };
        let engine = api.open(
            &tex,
            HWND::default(),
            &Parameters {
                width: iw as i32,
                height: ih as i32,
                fps: rate.round().max(1.) as i32,
                factor: if vfg { 9 } else { 1 },
                quality: s.quality,
                sr: s.sr.into(),
                hdr: s.hdr.into(),
                display_hdr: s.hdr.into(),
                peak: if s.peak == 0 { 1000 } else { s.peak },
                white: 1.,
                scale: tw as f32 / iw as f32,
            },
            false,
            &tmp.join("gpu.log"),
        )?;
        let mut dec = command(program, "ffmpeg.exe");
        dec.args(["-v", "error", "-xerror", "-nostdin"]);
        input(&mut dec, &j.input)?;
        dec.args([
            "-map",
            "0:V:0",
            "-vf",
            &format!("setpts=PTS-STARTPTS,{}scale={iw}:{ih}:flags=lanczos,setsar=1",if meta.hdr{"zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=mobius:desat=1,zscale=t=bt709:m=bt709:r=tv,format=yuv420p10le,"}else{""}),
            "-fps_mode",
            "cfr",
            "-r",
            &meta.rate.to_string(),
        ]);
        if photo {
            dec.args(["-frames:v", "1"]);
        }
        let mut dec = Guard(
            dec.args(["-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"])
                .stdout(Stdio::piped())
                .stderr(errors()?)
                .spawn()
                .map_err(err)?,
        );
        let mut reader = dec.0.stdout.take().unwrap();
        let mut enc = command(program, "ffmpeg.exe");
        enc.args([
            "-nostdin",
            "-v",
            "error",
            "-n",
            "-f",
            "rawvideo",
            "-pix_fmt",
            if !photo {
                if s.hdr { "p010le" } else { "nv12" }
            } else if s.hdr {
                "rgba64le"
            } else {
                "rgba"
            },
            "-s",
            &format!("{w}x{h}"),
            "-framerate",
            &rate.to_string(),
        ]);
        if !resume && !photo && meta.offset > 0. {
            enc.args(["-itsoffset", &meta.offset.to_string()]);
        }
        enc.args(["-i", "pipe:0"]);
        if resume {
            enc.args([
                "-fps_mode:v",
                "passthrough",
                "-video_track_timescale",
                "120000",
            ]);
        } else if !photo {
            // Mux in one pass so a second full-size temporary video is unnecessary.
            input(&mut enc, &j.input)?;
            enc.args([
                "-map",
                "0:v:0",
                "-map",
                "1:a?",
                "-map_chapters",
                "1",
                "-fps_mode:v",
                "passthrough",
            ]);
            if ext == "mkv" {
                enc.args([
                    "-map", "1:s?", "-map", "1:t?", "-c:a", "copy", "-c:s", "copy", "-c:t", "copy",
                ]);
            } else {
                enc.args(["-c:a", "aac", "-b:a", "256k", "-movflags", "+faststart"]);
                if fmt == "hevc" {
                    enc.args(["-tag:v", "hvc1"]);
                }
            }
        }
        if s.hdr {
            enc.args([
                "-vf",
                if !photo { "setparams=range=limited:color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc" } else { "scale=out_color_matrix=bt2020:out_range=tv,format=yuv420p10le,setparams=range=limited:color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc" },
                "-colorspace",
                "bt2020nc",
                "-color_primaries",
                "bt2020",
                "-color_trc",
                "smpte2084",
                "-color_range",
                "tv",
            ]);
        }
        let q = j.quality as usize;
        if photo {
            enc.args(["-frames:v", "1"]);
            match fmt {
                "jpg" => {
                    enc.args(["-q:v", ["6", "3", "1"][q], "-pix_fmt", "yuvj444p"]);
                }
                "webp" => {
                    enc.args([
                        "-c:v",
                        "libwebp",
                        "-quality",
                        ["80", "93", "100"][q],
                        "-lossless",
                        if q == 2 { "1" } else { "0" },
                    ]);
                }
                "avif" => {
                    enc.args([
                        "-c:v",
                        "libaom-av1",
                        "-still-picture",
                        "1",
                        "-cpu-used",
                        "6",
                        "-crf",
                        ["32", "22", "12"][q],
                    ]);
                    if !s.hdr {
                        enc.args(["-pix_fmt", "yuv444p"]);
                    }
                }
                "png" => {
                    enc.args(["-compression_level", "5"]);
                }
                _ => {}
            }
            enc.arg(&result);
        } else {
            if !s.hdr {
                enc.args([
                    "-vf",
                    "setparams=range=limited:color_primaries=bt709:color_trc=bt709:colorspace=bt709",
                    "-colorspace",
                    "bt709",
                    "-color_primaries",
                    "bt709",
                    "-color_trc",
                    "bt709",
                ]);
            }
            enc.args([
                "-c:v",
                &format!("{fmt}_nvenc"),
                "-preset",
                ["p3", "p5", "p6"][q],
                "-rc",
                "vbr",
                "-cq",
                ["26", "20", "15"][q],
                "-b:v",
                "0",
            ]);
            if streaming {
                enc.args([
                    "-g",
                    &rate.ceil().to_string(),
                    "-cluster_time_limit",
                    "500",
                    "-flush_packets",
                    "1",
                    "-stats_period",
                    "0.3",
                    "-progress",
                ])
                .arg(j.folder.join("clock.txt"));
            }
            enc.arg(if resume {
                tmp.join("tail.mp4")
            } else {
                result.clone()
            });
        }
        let mut enc = Guard(
            enc.stdin(Stdio::piped())
                .stderr(errors()?)
                .spawn()
                .map_err(err)?,
        );
        let mut writer = enc.0.stdin.take().unwrap();
        // One queued frame: overlap encoding and GPU readback with bounded RAM.
        let (tx, rx) = std::sync::mpsc::sync_channel::<std::sync::Arc<Vec<u8>>>(1);
        let (give, pool) = std::sync::mpsc::sync_channel(2);
        let pump = std::thread::spawn(move || -> R<()> {
            for frame in rx {
                writer.write_all(&frame).map_err(err)?;
                if let Ok(buf) = std::sync::Arc::try_unwrap(frame) {
                    let _ = give.try_send(buf);
                }
            }
            Ok(())
        });
        let send = |data| {
            tx.send(data)
                .map_err(|_| "Ошибка записи в FFmpeg".to_owned())
        };

        let raw_bytes = iw as usize * ih as usize * 4;
        // The SRGB shader view linearizes RGBA8 samples on the GPU. Keep the
        // decoded bytes intact for exact comparisons and transparent photos.
        let frame_bytes =
            w as usize * h as usize * (if s.hdr { 2 } else { 1 }) * (if photo { 8 } else { 3 }) / 2;
        let mut output = vec![0u8; frame_bytes];
        // Hand off one prepared input while VFG and NVENC work on earlier frames.
        // A rendezvous channel bounds the input working set even for 8K stills.
        let (ready, prepared) = std::sync::mpsc::sync_channel(0);
        let skip = checkpoint.anchor;
        let skip_repeats = j.skip_repeats.unwrap_or(true); // retain cadence when resuming legacy jobs
        let decoder = std::thread::spawn(move || -> R<()> {
            let mut raw = vec![0u8; raw_bytes];
            for _ in 0..skip {
                if CANCEL.load(Ordering::Acquire) {
                    return Err("Экспорт отменён".into());
                }
                reader.read_exact(&mut raw).map_err(err)?;
            }
            let mut previous = std::sync::Arc::new(Vec::new());
            let mut thumb = Vec::new();
            let mut current = Vec::new();
            loop {
                if CANCEL.load(Ordering::Acquire) {
                    return Err("Экспорт отменён".into());
                }
                if reader.read(&mut raw[..1]).map_err(err)? == 0 {
                    break;
                }
                reader.read_exact(&mut raw[1..]).map_err(err)?;
                if skip_repeats && !photo && raw == *previous {
                    if ready.send(None).is_err() {
                        break;
                    }
                    continue;
                }
                let mut cut = false;
                if vfg || s.nr {
                    current.clear();
                    current.extend(
                        raw.chunks_exact(4)
                            .step_by((raw.len() / 4 / 4093).max(1))
                            .map(|p| {
                                (p[0] as i32 * 54 + p[1] as i32 * 183 + p[2] as i32 * 19) >> 8
                            }),
                    );
                    cut = current
                        .iter()
                        .zip(&thumb)
                        .map(|(a, b): (&i32, &i32)| (a - b).abs())
                        .sum::<i32>()
                        > current.len() as i32 * 30;
                    std::mem::swap(&mut current, &mut thumb);
                }
                let frame = std::sync::Arc::new(raw);
                if ready.send(Some((frame.clone(), cut))).is_err() || photo {
                    break;
                }
                // The upload is synchronous with the next rendezvous.
                raw = std::sync::Arc::try_unwrap(previous).unwrap_or_default();
                raw.resize(raw_bytes, 0);
                previous = frame;
            }
            Ok(())
        });
        let mut last = std::sync::Arc::new(Vec::new());
        let max_interval = (rate / 8.).ceil().clamp(2., 16.) as u64;
        let mut n = skip;
        let mut last_unique = skip;
        let mut written = checkpoint.frames;
        let mut warming = resume;
        let mut anchor = 0u64;
        let mut timer = Instant::now();
        loop {
            if CANCEL.load(Ordering::Acquire) {
                return Err("Экспорт отменён".into());
            }
            if !photo && written > checkpoint.frames && PAUSE.load(Ordering::Acquire) {
                paused = true;
                break;
            }
            let Ok(input) = prepared.recv() else {
                break;
            };
            let tick = if vfg {
                (n as f64 * rate / meta.rate).round() as u64
            } else {
                n
            };
            n += 1;
            if input.is_none() {
                while written + max_interval <= tick + 1 {
                    if CANCEL.load(Ordering::Acquire) {
                        return Err("Экспорт отменён".into());
                    }
                    send(last.clone())?;
                    written += 1;
                }
                if timer.elapsed().as_millis() > 300 {
                    report(written, total, "Обработка");
                    timer = Instant::now();
                }
                continue;
            }
            let (raw, cut) = input.unwrap();
            if cut && let Some(p) = &mut pass {
                p.invalidate_history();
            }
            unsafe { ctx.UpdateSubresource(&tex, 0, None, raw.as_ptr().cast(), iw * 4, 0) }
            let nrtex = match &mut pass {
                Some(p) => Some(p.process(&tex, s.into())?),
                None => None,
            };
            let frame = nrtex.as_ref().unwrap_or(&tex);
            let gap = tick.saturating_sub(anchor);
            let count = interval(
                gap,
                tick.saturating_sub(written) + 1,
                max_interval,
                vfg && !warming && !cut && written > 0,
            );
            while written + (count as u64) <= tick {
                if CANCEL.load(Ordering::Acquire) {
                    return Err("Экспорт отменён".into());
                }
                send(last.clone())?;
                written += 1;
            }
            for i in 1..=count {
                if CANCEL.load(Ordering::Acquire) {
                    return Err("Экспорт отменён".into());
                }
                if output.is_empty() {
                    output = pool.try_recv().unwrap_or_else(|_| vec![0u8; frame_bytes]);
                }
                engine.file_frame(
                    if i == 1 { Some(frame) } else { None },
                    count,
                    i % count,
                    (w, h),
                    &mut output,
                )?;
                if photo && !s.hdr && matches!(fmt, "png" | "webp" | "tiff") {
                    for y in 0..h as usize {
                        for x in 0..w as usize {
                            output[4 * (y * w as usize + x) + 3] = raw[4
                                * ((y * ih as usize / h as usize) * iw as usize
                                    + x * iw as usize / w as usize)
                                + 3];
                        }
                    }
                }
                let data = std::sync::Arc::new(std::mem::take(&mut output));
                if i == count && !photo {
                    let retired = std::mem::replace(&mut last, data.clone());
                    if let Ok(buf) = std::sync::Arc::try_unwrap(retired) {
                        output = buf;
                    }
                }
                if warming {
                    continue;
                }
                send(data)?;
                written += 1;
            }
            warming = false;
            last_unique = n - 1;
            anchor = tick;
            if timer.elapsed().as_millis() > 250 || written == 1 {
                report(written, total, "Обработка");
                timer = Instant::now();
            }
        }
        if paused {
            report(written, total, "Сохранение паузы");
            drop(prepared);
            let _ = dec.0.kill();
            let _ = decoder.join();
            drop(tx);
            pump.join().map_err(|_| "Ошибка кодирования")??;
            enc.finish()?;
            let tail = tmp.join("tail.mp4");
            if !resume {
                let mut extract = command(program, "ffmpeg.exe");
                extract.args(["-nostdin", "-v", "error", "-n"]);
                input(&mut extract, &result)?;
                extract
                    .args([
                        "-map",
                        "0:v:0",
                        "-c:v",
                        "copy",
                        "-map_chapters",
                        "-1",
                        "-video_track_timescale",
                        "120000",
                    ])
                    .arg(&tail);
                Guard(extract.stderr(errors()?).spawn().map_err(err)?).finish()?;
            }
            checkpoint.save(&tail, written, total, last_unique)?;
            return Ok(());
        }
        decoder
            .join()
            .map_err(|_| "Ошибка потока декодирования".to_owned())??;
        dec.finish()?;
        if n == 0 {
            return Err("Нет декодированных кадров".into());
        }
        let expected = if vfg {
            (n as f64 * rate / meta.rate).round() as u64
        } else {
            n
        };
        while written < expected {
            if CANCEL.load(Ordering::Acquire) {
                return Err("Экспорт отменён".into());
            }
            send(last.clone())?;
            written += 1;
        }
        drop(tx);
        pump.join()
            .map_err(|_| "Ошибка потока кодирования".to_owned())??;
        enc.finish()?;
        report(written, written, "Сохранение и проверка");
        if resume {
            let mut list = String::new();
            for &(id, count, _) in &checkpoint.parts {
                list.push_str(&format!(
                    "file {}\nduration {:.9}\n",
                    part(id),
                    count as f64 / rate
                ));
            }
            let name = tmp.file_name().unwrap().to_string_lossy();
            list.push_str(&format!("file {name}/tail.mp4\n"));
            let playlist = j.folder.join(format!("{name}.ffconcat"));
            fs::write(&playlist, list).map_err(err)?;
            let combine = || -> R<()> {
                let mut enc = command(program, "ffmpeg.exe");
                enc.args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-n",
                    "-f",
                    "concat",
                    "-safe",
                    "0",
                    "-auto_convert",
                    "0",
                ]);
                if meta.offset > 0. {
                    enc.args(["-itsoffset", &meta.offset.to_string()]);
                }
                input(&mut enc, &playlist)?;

                if !photo {
                    // Mux in one pass so a second full-size temporary video is unnecessary.
                    input(&mut enc, &j.input)?;
                    enc.args([
                        "-map",
                        "0:v:0",
                        "-map",
                        "1:a?",
                        "-map_chapters",
                        "1",
                        "-fps_mode:v",
                        "passthrough",
                    ]);
                    if ext == "mkv" {
                        enc.args([
                            "-map", "1:s?", "-map", "1:t?", "-c:a", "copy", "-c:s", "copy", "-c:t",
                            "copy",
                        ]);
                    } else {
                        enc.args(["-c:a", "aac", "-b:a", "256k", "-movflags", "+faststart"]);
                        if fmt == "hevc" {
                            enc.args(["-tag:v", "hvc1"]);
                        }
                    }
                }

                enc.args(["-c:v", "copy", "-r:v", &rate.to_string()])
                    .arg(&result);
                Guard(enc.stderr(errors()?).spawn().map_err(err)?).finish()
            };
            let joined = combine();
            let _ = fs::remove_file(playlist);
            joined?;
        }
        let check = inspect(program, &result)?;
        if streaming {
            if written == 0 || expected != written || (check.width, check.height) != (w, h) {
                return Err("Ошибка проверки буфера".into());
            }
            return Ok(());
        }
        if !photo {
            let seconds = written as f64 / rate;
            if meta.duration > 0.
                && seconds + (meta.duration * 0.01_f64).max(2.) + meta.offset < meta.duration
            {
                return Err(format!(
                    "Неполное видео. Обработано {seconds:.1} с из {:.1} с",
                    meta.duration
                ));
            }
            if check.duration > 0. && check.duration + 0.5 < seconds {
                return Err("Результат короче обработанной видеодорожки".into());
            }
            for at in [0., seconds / 2., (seconds - 0.6).max(0.)] {
                if CANCEL.load(Ordering::Acquire) {
                    return Err("Экспорт отменён".into());
                }
                let mut test = command(program, "ffmpeg.exe");
                test.args([
                    "-v",
                    "error",
                    "-nostdin",
                    "-xerror",
                    "-ss",
                    &format!("{at:.4}"),
                ]);
                input(&mut test, &result)?;
                test.args([
                    "-map",
                    "0:V:0",
                    "-frames:v",
                    "1",
                    "-abort_on",
                    "empty_output",
                    "-f",
                    "null",
                    "-",
                ]);
                Guard(test.stderr(errors()?).spawn().map_err(err)?)
                    .finish()
                    .map_err(|_| format!("Не удалось декодировать кадр на {at:.1} с"))?;
            }
        }
        let mut verify = command(program, "ffprobe.exe");
        verify.args([
            "-v",
            "error",
            "-select_streams",
            "V:0",
            "-count_packets",
            "-show_entries",
            "stream=nb_read_packets",
            "-of",
            "csv=p=0",
        ]);
        input(&mut verify, &result)?;
        // Long clips can spend seconds scanning packets. Honour cancellation
        // here too. Only a single count goes to stdout, errors go to the log.
        let mut verifier = Guard(
            verify
                .stderr(errors()?)
                .stdout(Stdio::piped())
                .spawn()
                .map_err(err)?,
        );
        verifier.finish()?;
        let mut packets = String::new();
        verifier
            .0
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut packets)
            .map_err(err)?;
        if packets.trim().parse::<u64>().ok() != Some(written) || expected != written {
            return Err(format!(
                "Число сохранённых кадров не совпало с ожидаемым ({expected})."
            ));
        }
        if (check.width, check.height) != (w, h)
            || check.hdr != s.hdr
            || (!photo && (check.rate - rate).abs() > 0.05)
        {
            return Err(format!(
                "Проверка не пройдена: {}×{}, HDR {}, {} FPS (ожидалось {w}×{h}, HDR {}, {rate} FPS)",
                check.width, check.height, check.hdr, check.rate, s.hdr
            ));
        }
        Ok(())
    };
    if let Err(e) = encode() {
        // Closing the pipes on cancellation also causes expected FFmpeg write errors.
        if CANCEL.load(Ordering::Acquire) {
            return Err("Экспорт отменён".into());
        }
        let msg = fs::read_to_string(log).unwrap_or_default();
        return Err(format!("{e} {}", msg.chars().take(800).collect::<String>()));
    }
    if CANCEL.load(Ordering::Acquire) {
        return Err("Экспорт отменён".into());
    }
    if paused {
        return Ok(PathBuf::new());
    }
    if streaming {
        return Ok(result);
    }
    if dest.exists() {
        return Err("Файл с этим именем уже существует".into());
    }
    // MoveFileW refuses to replace a path created by another application.
    use std::os::windows::ffi::OsStrExt;
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    unsafe {
        windows::Win32::Storage::FileSystem::MoveFileW(
            windows::core::PCWSTR(wide(&result).as_ptr()),
            windows::core::PCWSTR(wide(&dest).as_ptr()),
        )
        .map_err(err)?;
    }
    if restoring {
        discard()?;
    }
    Ok(dest)
}

#[tauri::command]
pub fn export_exit(app: tauri::AppHandle) -> R<()> {
    if busy() {
        return Err("Экспорт ещё не завершён".into());
    }
    app.exit(0);
    Ok(())
}
static PAUSE: AtomicBool = AtomicBool::new(false);
#[derive(Serialize, Deserialize)]
struct Saved {
    job: Job,
    stamp: (u64, u128),
    frames: u64,
    total: u64,
    anchor: u64,
    parts: Vec<(u128, u64, u64)>,
}
fn manifest() -> R<PathBuf> {
    Ok(std::env::current_exe()
        .map_err(err)?
        .with_file_name("export-pause.json"))
}
fn stamp(p: &Path) -> R<(u64, u128)> {
    let m = fs::metadata(p).map_err(err)?;
    Ok((
        m.len(),
        m.modified()
            .map_err(err)?
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(err)?
            .as_nanos(),
    ))
}
fn part(id: u128) -> String {
    format!(".panevanta-part-{id}.mp4")
}
fn saved() -> R<Option<Saved>> {
    if std::env::var_os("PANE_PLAYER_CACHE").is_some() {
        return Ok(None);
    }
    let path = manifest()?;
    if !path.try_exists().map_err(err)? {
        return Ok(None);
    }
    serde_json::from_slice(&fs::read(path).map_err(err)?)
        .map(Some)
        .map_err(err)
}
fn discard() -> R<()> {
    if let Some(s) = saved()? {
        for (id, _, _) in s.parts {
            let path = s.job.folder.join(part(id));
            if path.try_exists().map_err(err)? {
                fs::remove_file(path).map_err(err)?;
            }
        }
        fs::remove_file(manifest()?).map_err(err)?;
    }
    Ok(())
}
impl Saved {
    fn save(&mut self, file: &Path, frames: u64, total: u64, anchor: u64) -> R<()> {
        let id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(err)?
            .as_nanos();
        let path = self.job.folder.join(part(id));
        let target = manifest()?;
        let new = target.with_extension("json.tmp");
        let len = fs::metadata(file).map_err(err)?.len();
        self.parts.push((id, frames - self.frames, len));
        self.frames = frames;
        self.total = total;
        self.anchor = anchor;
        fs::write(&new, serde_json::to_vec(self).map_err(err)?).map_err(err)?;
        if path.exists() {
            return Err("Фрагмент уже существует".into());
        }
        fs::rename(file, &path).map_err(err)?;
        if let Err(e) = fs::rename(new, target) {
            let _ = fs::remove_file(path);
            return Err(err(e));
        }
        Ok(())
    }
}
fn temp_files(folder: &Path) -> R<CleanPlan> {
    use std::os::windows::fs::MetadataExt;
    let folder = folder.canonicalize().map_err(err)?;
    if folder.parent().is_none() || !folder.is_dir() {
        return Err("Укажите папку экспорта".into());
    }
    let keep = saved()?
        .map(|s| s.parts.into_iter().map(|p| part(p.0)).collect::<Vec<_>>())
        .unwrap_or_default();
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    let mut bytes = 0u64;
    let valid = |s: &str| s.len() >= 16 && s.len() <= 22 && s.bytes().all(|b| b.is_ascii_digit());
    for entry in fs::read_dir(&folder).map_err(err)? {
        let e = entry.map_err(err)?;
        let n = e.file_name().to_string_lossy().into_owned();
        if !n.starts_with(".panevanta-") {
            continue;
        }
        let path = e.path();
        let meta = fs::symlink_metadata(&path).map_err(err)?;
        if meta.file_attributes() & 1024 != 0 {
            continue;
        }
        if let Some(id) = n
            .strip_prefix(".panevanta-part-")
            .and_then(|s| s.strip_suffix(".mp4"))
        {
            if valid(id) && meta.is_file() && !keep.contains(&n) {
                bytes += meta.len();
                files.push(path)
            }
            continue;
        }
        let base = n.strip_suffix(".ffconcat").unwrap_or(&n);
        let Some((pid, id)) = base.trim_start_matches(".panevanta-").split_once('-') else {
            continue;
        };
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        if !valid(id) || pid == 0 || base != format!(".panevanta-{pid}-{id}") {
            continue;
        }
        use windows::Win32::{
            Foundation::CloseHandle,
            System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        };
        unsafe {
            match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                Ok(h) => {
                    let _ = CloseHandle(h);
                    continue;
                }
                Err(e) if e.code().0 as u32 != 0x80070057 => continue,
                _ => {}
            }
        }
        if meta.is_file() && n.ends_with(".ffconcat") {
            bytes += meta.len();
            files.push(path);
            continue;
        }
        if !meta.is_dir() || n != base {
            continue;
        }
        let mut owned = Vec::new();
        let mut size = 0;
        let mut known = true;
        for child in fs::read_dir(&path).map_err(err)? {
            let f = child.map_err(err)?;
            let md = fs::symlink_metadata(f.path()).map_err(err)?;
            if !md.is_file()
                || md.file_attributes() & 1024 != 0
                || !matches!(
                    f.file_name().to_str(),
                    Some(
                        "ffmpeg.log"
                            | "gpu.log"
                            | "result.mkv"
                            | "result.mp4"
                            | "tail.mp4"
                            | "result.jpg"
                            | "result.png"
                            | "result.webp"
                            | "result.tiff"
                            | "result.bmp"
                            | "result.avif"
                    )
                )
            {
                known = false;
                break;
            }
            size += md.len();
            owned.push(f.path())
        }
        if known {
            files.extend(owned);
            bytes += size;
            dirs.push(path)
        }
    }
    Ok((files, dirs, bytes))
}
type CleanPlan = (Vec<PathBuf>, Vec<PathBuf>, u64);
static PLAN: Mutex<Option<CleanPlan>> = Mutex::new(None);
fn export_dirs() -> R<std::collections::BTreeSet<PathBuf>> {
    let path = manifest()?.with_file_name("export-folders.json");
    match fs::read(path) {
        Ok(data) => serde_json::from_slice(&data).map_err(err),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(err(e)),
    }
}
fn remember_dirs(job: &Job) -> R<()> {
    let mut dirs = export_dirs()?;
    let mut changed = false;
    for j in std::iter::once(job).chain(job.queue.iter()) {
        if j.folder.is_absolute() {
            changed |= dirs.insert(j.folder.clone())
        }
    }
    if changed {
        let target = manifest()?.with_file_name("export-folders.json");
        let tmp = target.with_extension("json.new");
        fs::write(&tmp, serde_json::to_vec(&dirs).map_err(err)?).map_err(err)?;
        fs::rename(tmp, target).map_err(err)?;
    }
    Ok(())
}
fn cleanup_all(previous: Vec<PathBuf>, remove: bool) -> R<Value> {
    let mut dirs = export_dirs()?;
    dirs.extend(previous.into_iter().filter(|p| p.is_absolute()).take(2));
    if let Some(s) = saved()? {
        dirs.insert(s.job.folder);
    }
    let mut visited = std::collections::BTreeSet::new();
    let mut plan: CleanPlan = Default::default();
    let mut skipped = 0;
    let mut locations = 0;
    for dir in dirs {
        let Ok(path) = dir.canonicalize() else {
            skipped += 1;
            continue;
        };
        if !visited.insert(path.to_string_lossy().to_lowercase()) {
            continue;
        }
        let Ok((files, folders, bytes)) = temp_files(&path) else {
            skipped += 1;
            continue;
        };
        if !files.is_empty() || !folders.is_empty() {
            locations += 1
        }
        plan.0.extend(files);
        plan.1.extend(folders);
        plan.2 += bytes;
    }
    plan.0.sort();
    plan.1.sort();
    let count = plan.0.len() + plan.1.len();
    let bytes = plan.2;
    let mut snapshot = PLAN.lock().unwrap();
    if remove {
        if snapshot.take().as_ref() != Some(&plan) {
            return Err("Список изменился. Проверьте временные файлы ещё раз.".into());
        }
        for p in plan.0 {
            fs::remove_file(p).map_err(err)?
        }
        for p in plan.1 {
            fs::remove_dir(p).map_err(err)?
        }
    } else {
        *snapshot = Some(plan)
    }
    Ok(json!({"count":count,"bytes":bytes,"locations":locations,"skipped":skipped}))
}
#[tauri::command]
pub async fn export_cleanup(
    window: tauri::WebviewWindow,
    previous: Vec<PathBuf>,
    remove: bool,
) -> R<Value> {
    if window.label() != "main" {
        return Err("Нет доступа".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        if BUSY.swap(true, Ordering::AcqRel) {
            return Err("Идёт экспорт".into());
        }
        let result = cleanup_all(previous, remove);
        BUSY.store(false, Ordering::Release);
        result
    })
    .await
    .map_err(err)?
}
#[tauri::command]
pub fn export_pause() -> R<()> {
    let mut p = PIPE.lock().unwrap();
    p.as_mut()
        .ok_or("Экспорт завершён")?
        .write_all(b"P")
        .map_err(err)
}
#[tauri::command]
pub fn export_discard() -> R<()> {
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err("Экспорт занят".into());
    }
    let result = discard();
    if result.is_ok() {
        *STATE.lock().unwrap() = None
    }
    BUSY.store(false, Ordering::Release);
    result
}
#[cfg(not(player_runtime))]
#[tauri::command]
pub fn export_resume(state: tauri::State<'_, crate::Application>) -> R<()> {
    let s = saved()?.ok_or("Нет сохранённого экспорта")?;
    launch_export(state, s.job, true)
}
static CANCEL: AtomicBool = AtomicBool::new(false);
static STATE: Mutex<Option<Value>> = Mutex::new(None);
static PIPE: Mutex<Option<std::process::ChildStdin>> = Mutex::new(None);
pub static BUSY: AtomicBool = AtomicBool::new(false);
pub fn busy() -> bool {
    BUSY.load(Ordering::Acquire)
}
#[tauri::command]
pub fn export_status() -> Value {
    let active = busy();
    let mut st = STATE.lock().unwrap().clone();
    if !active {
        if let Ok(Some(s)) = saved() {
            return json!({"busy":false,"paused":true,"job":s.job,"status":{"index":s.job.completed+1,"count":s.job.completed+1+s.job.queue.len(),"frames":s.frames,"total":s.total,"stage":"Пауза · сохранено на диск","error":st.take().and_then(|v|v.get("error").cloned())}});
        }
    }
    json!({"busy":active,"status":st})
}
#[tauri::command]
pub fn export_cancel() {
    PIPE.lock().unwrap().take();
}
#[cfg(not(player_runtime))]
#[tauri::command]
pub fn export_start(state: tauri::State<'_, crate::Application>, job: Job) -> R<()> {
    launch_export(state, job, false)
}
static MEASURING: AtomicBool = AtomicBool::new(false);
#[tauri::command]
pub async fn export_adapter() -> R<String> {
    tauri::async_runtime::spawn_blocking(|| {
        let program = std::env::current_exe().map_err(err)?;
        let api = EngineApi::load(program.parent().unwrap())?;
        let device = api.capture_device().map_err(err)?;
        let access: IDirect3DDxgiInterfaceAccess = device.cast().map_err(err)?;
        let dev: windows::Win32::Graphics::Dxgi::IDXGIDevice = unsafe {
            let d: ID3D11Device = access.GetInterface().map_err(err)?;
            d.cast().map_err(err)?
        };
        let desc = unsafe { dev.GetAdapter().and_then(|a| a.GetDesc()).map_err(err)? };
        Ok(String::from_utf16_lossy(&desc.Description)
            .trim_end_matches('\0')
            .to_string())
    })
    .await
    .map_err(err)?
}
struct Trial(PathBuf);
impl Drop for Trial {
    fn drop(&mut self) {
        // Only a private directory created exclusively for this trial.
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn measure(mut j: Job) -> R<Value> {
    if saved()?.is_some() {
        return Err("Сначала завершите приостановленный экспорт".into());
    }
    let exe = std::env::current_exe().map_err(err)?;
    let program = exe.parent().unwrap();
    let info = inspect(program, &j.input)?;
    if info.photo || info.duration < 3. {
        return Err("Нужно видео длительностью от 3 секунд".into());
    }
    let dir = std::env::temp_dir().join(format!(
        "Panevanta-Sample-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(err)?
            .as_nanos()
    ));
    fs::create_dir(&dir).map_err(err)?;
    let _trial = Trial(dir.clone());
    let clip = dir.join("sample.mkv");
    let mut c = command(program, "ffmpeg.exe");
    c.args([
        "-nostdin",
        "-v",
        "error",
        "-ss",
        &format!(
            "{:.3}",
            (info.duration * 0.35).min((info.duration - 8.).max(0.))
        ),
    ]);
    input(&mut c, &j.input)?;
    let cut = c
        .args([
            "-t",
            "8",
            "-map",
            "0:V:0",
            "-map",
            "0:a:0?",
            "-c",
            "copy",
            "-avoid_negative_ts",
            "make_zero",
        ])
        .arg(&clip)
        .output()
        .map_err(err)?;
    if !cut.status.success() {
        return Err("Не удалось подготовить образец видео".into());
    }
    j.folder = dir;
    j.input = clip;
    j.queue.clear();
    j.completed = 0;
    let mut child = Guard(
        Command::new(exe)
            .arg("--export-worker")
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(err)?,
    );
    writeln!(
        child.0.stdin.take().unwrap(),
        "{}",
        serde_json::to_string(&j).map_err(err)?
    )
    .map_err(err)?;
    let start = Instant::now();
    let mut rate = 0.;
    let mut frames = 0;
    let mut done = false;
    for line in BufReader::new(child.0.stdout.take().unwrap()).lines() {
        let Ok(v) = serde_json::from_str::<Value>(&line.map_err(err)?) else {
            continue;
        };
        if let Some(msg) = v["error"].as_str() {
            return Err(msg.into());
        }
        if let Some(f) = v["speed"].as_f64() {
            rate = f
        }
        if let Some(n) = v["frames"].as_u64() {
            frames = n
        }
        if v["path"].is_string() {
            done = true
        }
    }
    if !child.0.wait().map_err(err)?.success() || !done || frames == 0 {
        return Err("Не удалось завершить замер".into());
    }
    let elapsed = start.elapsed().as_secs_f64();
    if rate <= 0. {
        rate = frames as f64 / elapsed.max(0.01)
    }
    Ok(json!({"fps":rate,"frames":frames,"elapsed":elapsed}))
}
#[tauri::command]
pub async fn export_measure(window: tauri::WebviewWindow, job: Job) -> R<Value> {
    if window.label() != "main" || MEASURING.swap(true, Ordering::AcqRel) {
        return Err("Замер уже выполняется".into());
    }
    let result = tauri::async_runtime::spawn_blocking(move || {
        if busy() {
            return Err("Идёт экспорт".into());
        }
        measure(job)
    })
    .await;
    MEASURING.store(false, Ordering::Release);
    result.map_err(err)?
}
#[cfg(not(player_runtime))]
fn launch_export(state: tauri::State<'_, crate::Application>, job: Job, resuming: bool) -> R<()> {
    if MEASURING.load(Ordering::Acquire) {
        return Err("Дождитесь замера".into());
    }
    if saved()?.is_some() != resuming {
        return Err("Сначала продолжите или удалите сохранённый экспорт".into());
    }
    let tuning = state.tuning.lock().unwrap();
    if tuning.is_some() || !matches!(state.capture.phase(), "idle" | "error") {
        return Err("Сначала остановите обработку экрана и автоподбор.".into());
    }
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err("Экспорт уже запущен".into());
    }
    let payload = serde_json::to_string(&job).unwrap();
    let launch = || -> R<Guard> {
        remember_dirs(&job)?;
        let mut p = Guard(
            Command::new(std::env::current_exe().map_err(err)?)
                .arg("--export-worker")
                .env("PANE_PARENT_PIPE", "1")
                .creation_flags(0x08000000)
                .stdout(Stdio::piped())
                .stdin(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(err)?,
        );
        let mut pipe = p.0.stdin.take().unwrap();
        writeln!(pipe, "{payload}").map_err(err)?;
        *PIPE.lock().unwrap() = Some(pipe);
        Ok(p)
    };
    let mut child = match launch() {
        Ok(p) => p,
        Err(e) => {
            BUSY.store(false, Ordering::Release);
            return Err(e);
        }
    };
    *STATE.lock().unwrap() = Some(json!({"stage":"Открытие файла"}));
    std::thread::spawn(move || {
        for line in BufReader::new(child.0.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
        {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                *STATE.lock().unwrap() = Some(v);
            }
        }
        let code = child.0.wait();
        PIPE.lock().unwrap().take();
        let mut st = STATE.lock().unwrap();
        if !st
            .as_ref()
            .is_some_and(|v| v["paused"] == true || v["path"].is_string() || v["error"].is_string())
        {
            *st = Some(
                json!({"error":format!("Процесс экспорта прервался. Проверьте наличие видеопамяти. {code:?}")}),
            );
        }
        BUSY.store(false, Ordering::Release);
    });
    Ok(())
}
#[tauri::command]
pub fn export_reveal() -> R<()> {
    let st = STATE.lock().unwrap();
    let path = st
        .as_ref()
        .and_then(|v| v["path"].as_str())
        .ok_or("Нет готового файла")?;
    let explorer =
        PathBuf::from(std::env::var_os("SystemRoot").ok_or("Windows")?).join("explorer.exe");
    Command::new(explorer)
        .arg("/select,")
        .arg(path)
        .spawn()
        .map_err(err)?;
    Ok(())
}
fn choose(owner: isize, folder: bool) -> windows::core::Result<Vec<PathBuf>> {
    use windows::Win32::{System::Com::*, UI::Shell::*};
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let mut options =
                dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_FILEMUSTEXIST;
            if folder {
                options |= FOS_PICKFOLDERS;
            } else {
                options |= FOS_ALLOWMULTISELECT;
            }
            dialog.SetOptions(options)?;
            dialog.Show(Some(HWND(owner as _)))?;
            let files = dialog.GetResults()?;
            let mut paths = Vec::new();
            for i in 0..files.GetCount()? {
                let ptr = files.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let path = ptr.to_string();
                CoTaskMemFree(Some(ptr.as_ptr().cast()));
                paths.push(PathBuf::from(path?));
            }
            Ok(paths)
        })();
        CoUninitialize();
        result
    }
}
#[tauri::command]
pub async fn export_pick(
    window: tauri::WebviewWindow,
    folder: bool,
    dropped: Option<Value>,
) -> R<Value> {
    let owner = window.hwnd().map_err(err)?.0 as isize;
    tauri::async_runtime::spawn_blocking(move || -> R<Value> {
        let paths: Vec<PathBuf> = if let Some(path) = dropped {
            if path.is_array() {
                serde_json::from_value(path).map_err(err)?
            } else {
                vec![serde_json::from_value(path).map_err(err)?]
            }
        } else {
            match choose(owner, folder) {
                Ok(p) => p,
                Err(e) if e.code().0 as u32 == 0x800704c7 => return Ok(Value::Null),
                Err(e) => return Err(err(e)),
            }
        };
        if folder {
            return Ok(json!({"path":paths.first()}));
        }
        let exe = std::env::current_exe().map_err(err)?;
        let mut items = Vec::new();
        let mut errors = Vec::new();
        for path in paths {
            match inspect(exe.parent().unwrap(), &path) {
                Ok(info) => items.push(json!({"path":path,"folder":path.parent(),"info":info})),
                Err(e) => errors.push(format!("{} · {}", path.display(), e)),
            }
        }
        if items.is_empty() {
            return Err(errors.join(" · "));
        }
        Ok(json!({"items":items,"errors":errors}))
    })
    .await
    .map_err(err)?
}

// Keep the queue in a lightweight supervisor. Each item gets fresh GPU/SDK state.
// Pass the remaining queue through so a checkpoint can restore it after exit.
fn isolated(job: &Job) -> R<PathBuf> {
    let mut proc = Guard(
        Command::new(std::env::current_exe().map_err(err)?)
            .arg("--export-worker")
            .env("PANE_PARENT_PIPE", "1")
            .env("PANE_QUEUE_ITEM", "1")
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(err)?,
    );
    let mut pipe = proc.0.stdin.take();
    writeln!(
        pipe.as_mut().unwrap(),
        "{}",
        serde_json::to_string(job).map_err(err)?
    )
    .map_err(err)?;
    let output = proc.0.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut result = Err("Процесс обработки файла прервался".to_string());
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if let Some(p) = v["path"].as_str() {
                    result = Ok(PathBuf::from(p))
                } else if v["paused"] == true {
                    result = Ok(PathBuf::new())
                } else if let Some(e) = v["error"].as_str() {
                    result = Err(e.to_string())
                } else {
                    println!("{line}")
                }
            }
        }
        result
    });
    let mut sent = false;
    while proc.0.try_wait().map_err(err)?.is_none() {
        if CANCEL.load(Ordering::Acquire) {
            pipe.take();
        } else if !sent && PAUSE.load(Ordering::Acquire) {
            if let Some(w) = &mut pipe {
                let _ = w.write_all(b"P");
            }
            sent = true;
        }
        std::thread::sleep(std::time::Duration::from_millis(45));
    }
    reader
        .join()
        .map_err(|_| "Не удалось прочитать результат экспорта".to_string())?
}
pub fn worker() {
    let result = (|| -> R<PathBuf> {
        let program = std::env::current_exe()
            .map_err(err)?
            .parent()
            .unwrap()
            .to_owned();
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map_err(err)?;
        let mut job: Job = serde_json::from_str(&line).map_err(err)?;
        if std::env::var_os("PANE_PARENT_PIPE").is_some() {
            std::thread::spawn(|| {
                let mut byte = [0];
                while let Ok(1) = std::io::stdin().read(&mut byte) {
                    if byte[0] == b'P' {
                        PAUSE.store(true, Ordering::Release);
                    }
                }
                CANCEL.store(true, Ordering::Release);
            });
        }
        let count = job.completed + job.queue.len() + 1;
        JOBS.store(count, Ordering::Relaxed);
        let item = std::env::var_os("PANE_QUEUE_ITEM").is_some();
        let mut failures = Vec::<String>::new();
        let mut last = None;
        loop {
            if CANCEL.load(Ordering::Acquire) {
                return Err("Экспорт отменён".into());
            }
            ORDINAL.store(job.completed + 1, Ordering::Relaxed);
            *CURRENT.lock().unwrap() = job
                .input
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            *SPEED.lock().unwrap() = None;
            report(0, 0, "Открытие файла");
            let outcome = if count > 1 && !item {
                isolated(&job)
            } else {
                run(&program, job.clone())
            };
            if item {
                return outcome;
            }
            match outcome {
                Ok(path) if path.as_os_str().is_empty() => return Ok(path),
                Ok(path) => last = Some(path),
                Err(e) if CANCEL.load(Ordering::Acquire) || saved()?.is_some() => return Err(e),
                Err(e) => failures.push(format!("{} · {e}", job.input.display())),
            }
            if job.queue.is_empty() {
                break;
            }
            let mut next = job.queue.remove(0);
            next.queue = job.queue;
            next.completed = job.completed + 1;
            job = next;
            if PAUSE.load(Ordering::Acquire) {
                let checkpoint = Saved {
                    stamp: stamp(&job.input)?,
                    job,
                    frames: 0,
                    total: 0,
                    anchor: 0,
                    parts: vec![],
                };
                let path = manifest()?;
                let temp = path.with_extension("json.tmp");
                fs::write(&temp, serde_json::to_vec(&checkpoint).map_err(err)?).map_err(err)?;
                fs::rename(temp, path).map_err(err)?;
                return Ok(PathBuf::new());
            }
        }
        if !failures.is_empty() {
            return Err(format!(
                "Ошибок: {} из {count}. {}",
                failures.len(),
                failures.join(" · ")
            ));
        }
        last.ok_or("Очередь пуста".into())
    })();
    match result {
        Ok(path) if path.as_os_str().is_empty() => {
            println!("{}", json!({"stage":"Пауза","paused":true}))
        }
        Ok(path) => println!(
            "{}",
            json!({"path":path,"stage":"Готово","count":JOBS.load(Ordering::Relaxed)})
        ),
        Err(e) => {
            println!("{}", json!({"error":e}));
            std::process::exit(1)
        }
    }
}
