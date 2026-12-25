use super::*;
use std::os::windows::process::CommandExt;
pub fn http(url: &str) -> R<tauri::Url> {
    let u = tauri::Url::parse(url).map_err(|_| "Проверьте ссылку")?;
    if !matches!(u.scheme(), "http" | "https")
        || u.host_str().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
    {
        return Err("Нужна ссылка HTTP или HTTPS".into());
    }
    Ok(u)
}
fn movie(u: &tauri::Url) -> Option<&str> {
    if !matches!(
        u.host_str()?,
        "kino.bz" | "www.kino.bz" | "on.kinohub.vip" | "kinohub.vip"
    ) {
        return None;
    }
    let id = u.path().trim_end_matches('/').strip_prefix("/movie/")?;
    (id.len() <= 12 && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}
fn sources(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(rows) = v["data"].as_array().or_else(|| v.as_array()) {
        let mut ordered: Vec<_> = rows.iter().collect();
        ordered.sort_by_key(|r| {
            !matches!(
                r["type"]
                    .as_str()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .as_str(),
                "alloha" | "aloha"
            )
        });
        for row in ordered {
            let Some(s) = row["iframeUrl"].as_str() else {
                continue;
            };
            let Ok(u) = http(s) else { continue };
            let Some(host) = u.domain() else { continue };
            if u.scheme() != "https"
                || u.port().is_some()
                || !host.contains('.')
                || host.ends_with(".localhost")
                || host.ends_with(".local")
                || out.iter().any(|x| x == s)
            {
                continue;
            }
            out.push(s.to_owned())
        }
    }
    out
}
fn catalog(bin: &std::path::Path, id: &str) -> R<Vec<String>> {
    let output = std::process::Command::new(bin.join("deno.exe"))
        .current_dir(bin)
        .creation_flags(0x08000000)
        .args([
            "run",
            "--no-config",
            "--no-prompt",
            "--allow-net=api.kinobox.tv:443",
            "-",
            id,
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut child = output;
    std::io::Write::write_all(
        &mut child.stdin.take().unwrap(),
        include_bytes!("catalog.js"),
    )
    .map_err(|e| e.to_string())?;
    let response = child.wait_with_output().map_err(|e| e.to_string())?;
    if !response.status.success() {
        return Err(format!(
            "Kinobox не предоставил список источников для фильма {id}. Проверьте доступность каталога."
        ));
    }
    let rows = sources(
        &serde_json::from_slice(&response.stdout).map_err(|_| "Неожиданный ответ Kinobox")?,
    );
    if rows.is_empty() {
        return Err("В каталоге нет доступных источников для этого фильма".into());
    }
    Ok(rows)
}
#[tauri::command]
pub async fn resolve_video(
    window: WebviewWindow,
    url: String,
    quality: u32,
    catalog_rows: Option<Value>,
    picks: Option<Value>,
) -> R<Value> {
    if window.label() != "main" {
        return Err("Нет доступа".into());
    }
    let parsed = http(&url)?;

    if [".mp4", ".mkv", ".webm", ".mpd", ".mov", ".ts", ".avi"]
        .iter()
        .any(|end| parsed.path().to_lowercase().ends_with(end))
    {
        return Ok(
            json!({"video":url,"title":parsed.path_segments().and_then(|mut a|a.next_back()).unwrap_or("Видео")}),
        );
    }
    tauri::async_runtime::spawn_blocking(move || {
        let bin = program().join("Player");
        if parsed.path().to_ascii_lowercase().ends_with(".m3u8") {
            let title = parsed
                .path_segments()
                .and_then(|mut a| a.next_back())
                .unwrap_or("HLS");
            return match extract(&bin, &url, quality, None) {
                Ok(mut stream) => {
                    stream["title"] = json!(title);
                    Ok(stream)
                }
                Err(_) if quality == 0 => Ok(json!({"video":url,"title":title})),
                Err(e) => Err(e),
            };
        }
        if let Some(id) = movie(&parsed) {
            let mut picks = picks.unwrap_or(json!({}));
            let requested_voice = picks["voice"].clone();
            let audio_language = picks["audioLanguage"].as_str().unwrap_or("").to_owned();
            if let Some(m) = picks.as_object_mut() {
                m.remove("audioLanguage");
                if !audio_language.is_empty() {
                    m.remove("voice");
                }
            }
            let mut rows = catalog_rows.as_ref().map(sources).unwrap_or_default();
            if rows.is_empty() {
                rows = catalog(&bin, id)?;
            }
            let mut details = Vec::new();
            let mut order = rows.clone();
            order.sort_by_key(|u| !u.starts_with("https://api.datavex.ws/"));
            for src in &order {
                match stream_view::find(&window, src, &picks) {
                    Ok(link) => {
                        let origin = http(src)?;
                        let host = origin.host_str().unwrap_or_default();
                        let mut result = match extract(&bin, &link.url, quality, None) {
                            Ok(value) => value,
                            Err(_) => {
                                details.push(format!("{host}: плейлист недоступен"));
                                continue;
                            }
                        };
                        if let Some(wanted) = requested_voice.as_str() {
                            let low = wanted.to_lowercase();
                            let lang = if !audio_language.is_empty() {
                                audio_language.as_str()
                            } else if low.starts_with("укр") {
                                "uk"
                            } else if low.starts_with("рус") {
                                "ru"
                            } else {
                                ""
                            };
                            let selected = result["renditions"]
                                .as_array()
                                .and_then(|a| {
                                    a.iter()
                                        .find(|x| {
                                            x["name"]
                                                .as_str()
                                                .is_some_and(|s| s.to_lowercase().contains(&low))
                                        })
                                        .or_else(|| {
                                            a.iter().rev().find(|x| {
                                                !lang.is_empty()
                                                    && x["language"]
                                                        .as_str()
                                                        .is_some_and(|s| s.starts_with(lang))
                                            })
                                        })
                                })
                                .map(|v| v["url"].clone());
                            if let Some(a) = selected {
                                result["audio"] = a;
                            } else if link.same_manifest || picks["voice"].is_null() {
                                details.push("В плейлисте нет выбранной озвучки".into());
                                continue;
                            }
                        }
                        // Keep the available HLS audio renditions alongside the selected video.
                        let referer = format!("{}/", origin.origin().ascii_serialization());
                        result["referer"] = json!(referer);
                        result["agent"] = json!(link.agent);
                        let mut validation = first_frame(&result);
                        if validation.is_err()
                            && (requested_voice.is_string()
                                || matches!(
                                    validation.as_ref().err().map(String::as_str),
                                    Some("tls" | "тайм-аут первого кадра" | "i/o error")
                                ))
                        {
                            // Retry the selected rendition once, keeping the current video on failure.
                            std::thread::sleep(std::time::Duration::from_millis(450));
                            validation = first_frame(&result);
                        }
                        match validation {
                            Ok(duration) => {
                                result["title"] = json!(format!("Фильм · {id} · {host}"));
                                result["length"] = json!(duration);
                                result["choices"] = link.choices;
                                if requested_voice.is_string()
                                    && result["choices"]["voice"].is_object()
                                {
                                    result["choices"]["voice"]["active"] = requested_voice.clone();
                                }
                                result["provider"] = json!(host);
                                return Ok(result);
                            }
                            Err(reason) => details.push(format!(
                                "{host}: найдено {:?}p, {reason}",
                                result["height"].as_u64().unwrap_or(0)
                            )),
                        }
                    }
                    Err(e) => {
                        if !details.contains(&e) {
                            details.push(e)
                        }
                    }
                }
            }
            if requested_voice.is_string() || picks.as_object().is_some_and(|x| !x.is_empty()) {
                return Err(details.join(" · "));
            }
            for group in rows.chunks(3) {
                let found = std::thread::scope(|scope| {
                    let tasks: Vec<_> = group
                        .iter()
                        .map(|src| scope.spawn(|| extract(&bin, src, quality, Some(&parsed))))
                        .collect();
                    for (src, task) in group.iter().zip(tasks) {
                        let Ok(res) = task.join() else { continue };
                        match res {
                            Ok(v) => return Some(v),
                            Err(reason) => {
                                let label = catalog_rows
                                    .as_ref()
                                    .and_then(Value::as_array)
                                    .and_then(|a| {
                                        a.iter()
                                            .find(|r| r["iframeUrl"].as_str() == Some(src.as_str()))
                                    })
                                    .and_then(|r| r["type"].as_str())
                                    .unwrap_or("Источник");
                                details.push(format!(
                                    "{} — {}",
                                    label.chars().take(24).collect::<String>(),
                                    reason
                                ));
                            }
                        }
                    }
                    None
                });
                if let Some(v) = found {
                    return Ok(v);
                }
            }
            return Err(format!("Нет прямого потока. {}", details.join(" · ")));
        }
        extract(&bin, &url, quality, None)
    })
    .await
    .map_err(|e| e.to_string())?
}
fn first_frame(v: &Value) -> R<f64> {
    use std::{
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };
    let url = v["video"].as_str().ok_or("нет адреса")?;
    let mut cmd = Command::new(crate::desktop::dependencies(&program()).join("FFmpeg/ffprobe.exe"));
    cmd.creation_flags(0x08000000).args([
        "-v",
        "warning",
        "-rw_timeout",
        "6000000",
        "-user_agent",
        v["agent"].as_str().unwrap_or("RTX Video Player"),
        "-referer",
        v["referer"].as_str().unwrap_or(""),
        "-select_streams",
        "v:0",
        "-read_intervals",
        "%+#12",
        "-show_entries",
        "frame=width,height:format=duration",
        "-of",
        "json",
        "-i",
        url,
    ]);
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    fn bounded(mut stream: impl std::io::Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
        thread::spawn(move || {
            let mut v = Vec::new();
            let mut b = [0; 4096];
            while let Ok(n) = stream.read(&mut b) {
                if n == 0 {
                    break;
                }
                if v.len() < 65536 {
                    v.extend_from_slice(&b[..n]);
                }
            }
            v
        })
    }
    let stdout = bounded(child.stdout.take().unwrap());
    let stderr = bounded(child.stderr.take().unwrap());
    let mut expired = false;
    let start = Instant::now();
    while child.try_wait().map_err(|e| e.to_string())?.is_none() {
        if start.elapsed() > Duration::from_secs(15) {
            let _ = child.kill();
            let _ = child.wait();
            expired = true;
            break;
        }
        thread::sleep(Duration::from_millis(70))
    }
    let meta: Value =
        serde_json::from_slice(&stdout.join().unwrap_or_default()).unwrap_or_default();
    let errors = stderr.join().unwrap_or_default();
    let msg = String::from_utf8_lossy(&errors).to_lowercase();
    if !meta["frames"][0]["width"].is_number() {
        return Err([
            "403",
            "404",
            "server returned",
            "tls",
            "http error",
            "failed to open segment",
            "failed to open",
            "keepalive",
            "host",
            "invalid url",
            "protocol",
            "invalid response",
            "end of file",
            "error when loading first segment",
            "certificate",
            "timed out",
            "invalid data",
            "connection",
            "unsupported",
            "not on whitelist",
            "extension",
            "i/o error",
        ]
        .iter()
        .find(|word| msg.contains(**word))
        .copied()
        .unwrap_or(if expired {
            "тайм-аут первого кадра"
        } else {
            "нет видеокадров"
        })
        .into());
    }
    let duration = meta["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or_default();
    if duration > 0. && duration < 180. {
        return Err("короткий клип".into());
    }
    Ok(duration)
}
fn declared_media(
    bin: &std::path::Path,
    page: &str,
    referer: &str,
) -> Option<Result<String, String>> {
    let host = http(page).ok()?.domain()?.to_owned();
    let mut cmd = std::process::Command::new(bin.join("deno.exe"))
        .creation_flags(0x08000000)
        .args([
            "run",
            "--no-config",
            "--no-prompt",
            &format!("--allow-net={host}:443"),
            "-",
            page,
            referer,
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    std::io::Write::write_all(&mut cmd.stdin.take()?, include_bytes!("media_tags.js")).ok()?;
    let result = cmd.wait_with_output().ok()?;
    if !result.status.success() {
        let message = match result.status.code()? {
            2 => format!(
                "HTTP {}",
                std::str::from_utf8(&result.stdout)
                    .ok()?
                    .trim()
                    .parse::<u16>()
                    .ok()?
            ),
            3 => "неизвестный формат ответа".into(),
            4 => "страница больше 2 МБ".into(),
            5 => "страница без прямой ссылки".into(),
            6 => "перенаправление на другой адрес".into(),
            7 => "ошибка соединения".into(),
            8 => "тайм-аут".into(),
            _ => return None,
        };
        return Some(Err(message));
    }
    let url = http(std::str::from_utf8(&result.stdout).ok()?.trim()).ok()?;
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.domain()?.contains('.')
        || url.domain()?.ends_with(".local")
        || url.domain()?.ends_with(".localhost")
    {
        return None;
    }
    Some(Ok(url.to_string()))
}
fn extract(
    bin: &std::path::Path,
    url: &str,
    quality: u32,
    origin: Option<&tauri::Url>,
) -> R<Value> {
    let catalog_source = origin.is_some();
    let referer = origin
        .map(|url| format!("{}/", url.origin().ascii_serialization()))
        .unwrap_or_default();
    let cap = if quality == 0 {
        4320
    } else {
        quality.min(4320)
    };
    let fmt = format!("bv*[height<={cap}]+ba/b[height<={cap}]/b");
    let out = std::process::Command::new(bin.join("yt-dlp.exe"))
        .current_dir(bin)
        .creation_flags(0x08000000)
        .args(if catalog_source {
            vec!["--referer", referer.as_str(), "--extractor-retries", "0"]
        } else {
            vec![]
        })
        .args([
            "--ignore-config",
            "--no-playlist",
            "--no-cache-dir",
            "--no-warnings",
            "--socket-timeout",
            "10",
            "--retries",
            "1",
            "--js-runtimes",
        ])
        .arg(format!("deno:{}", bin.join("deno.exe").display()))
        .args(["-J", "-f", &fmt, "--", &url])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        if catalog_source {
            if let Some(result) = declared_media(bin, url, &referer) {
                let media = result?;
                if media == url {
                    return Ok(json!({"video":url,"title":"Видео"}));
                }
                return extract(bin, &media, quality, None);
            }
            let msg = String::from_utf8_lossy(&out.stderr);
            return Err(if msg.contains("Unsupported URL") {
                "ссылка не распознана"
            } else if msg.contains("403") {
                "доступ ограничен"
            } else if msg.contains("certificate") {
                "сертификат"
            } else if msg.contains("timed out") {
                "тайм-аут"
            } else if msg.contains("DRM") {
                "DRM"
            } else if msg.contains("Unable to download") {
                "ошибка сети"
            } else {
                "поток не найден"
            }
            .into());
        }
        return Err("Не удалось получить прямой видеопоток. Проверьте доступность видео или вставьте ссылку на MP4, HLS или DASH.".to_string());
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let first = &v["requested_formats"][0];
    let video = first["url"]
        .as_str()
        .or_else(|| v["url"].as_str())
        .ok_or("Нет доступного потока")?;
    http(video)?;
    let audio = v["requested_formats"][1]["url"]
        .as_str()
        .filter(|a| *a != video);
    if let Some(a) = audio {
        http(a)?;
    }
    let mut captions = Vec::new();
    for (field, automatic) in [("subtitles", false), ("automatic_captions", true)] {
        if let Some(langs) = v[field].as_object() {
            for (code, options) in langs.iter().take(256) {
                if code == "live_chat" || code.len() > 40 {
                    continue;
                }
                let Some(track) = options.as_array().and_then(|items| {
                    items
                        .iter()
                        .filter(|t| {
                            matches!(t["ext"].as_str(), Some("vtt" | "srt" | "ass" | "ttml"))
                                && t["url"].as_str().is_some_and(|s| http(s).is_ok())
                        })
                        .min_by_key(|t| t["ext"] != "vtt")
                }) else {
                    continue;
                };
                captions.push(json!({"language":code,"url":track["url"],"name":track["name"],"auto":automatic}));
            }
        }
    }
    let mut audio_options = Vec::new();
    let mut sizes = std::collections::BTreeSet::new();
    if let Some(formats) = v["formats"].as_array() {
        for f in formats {
            if f["vcodec"] == "none"
                && f["url"]
                    .as_str()
                    .is_some_and(|s| s != video && http(s).is_ok())
            {
                audio_options
                    .push(json!({"url":f["url"],"name":f["format_note"],"language":f["language"]}));
            }
            if f["vcodec"] != "none" && f["protocol"] != "mhtml" && f["ext"] != "mhtml" {
                if let Some(h) = f["height"].as_u64() {
                    if h > 0 {
                        sizes.insert(h);
                    }
                }
            }
        }
    }
    Ok::<_, String>(
        json!({"video":video,"multi_video":v["formats"].as_array().is_some_and(|a|a.iter().filter(|f|f["height"].is_number()&&f["url"]==video).count()>1),"captions":captions,"renditions":audio_options,"agent":first["http_headers"]["User-Agent"].as_str().or(v["http_headers"]["User-Agent"].as_str()),"audio":audio,"title":v["title"],"sizes":sizes,"height":first["height"].as_u64().or(v["height"].as_u64())}),
    )
}
