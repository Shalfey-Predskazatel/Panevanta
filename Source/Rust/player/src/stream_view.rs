use super::*;
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use webview2_com::{
    Microsoft::Web::WebView2::Win32::*, PermissionRequestedEventHandler,
    WebResourceResponseReceivedEventHandler, take_pwstr,
};
use wvcore::{Interface as _, PWSTR};
static ID: AtomicU64 = AtomicU64::new(1);
struct Temp(tauri::WebviewWindow);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = self.0.destroy();
    }
}
pub struct Stream {
    pub url: String,
    pub agent: String,
    pub choices: Value,
    pub same_manifest: bool,
}
fn candidate(
    args: ICoreWebView2WebResourceResponseReceivedEventArgs,
) -> wvcore::Result<Option<Stream>> {
    unsafe {
        let resp = args.Response()?;
        let mut code = 0;
        resp.StatusCode(&mut code)?;
        if !(200..300).contains(&code) {
            return Ok(None);
        }
        let mut val = PWSTR::null();
        resp.Headers()?
            .GetHeader(wvcore::w!("Content-Type"), &mut val)?;
        let mime = take_pwstr(val).to_ascii_lowercase();
        let mut path = PWSTR::null();
        args.Request()?.Uri(&mut path)?;
        let addr = take_pwstr(path);
        if addr.len() > 8192 {
            return Ok(None);
        }
        let Ok(u) = online::http(&addr) else {
            return Ok(None);
        };
        if u.scheme() != "https"
            || u.port().is_some()
            || !u.domain().is_some_and(|h| {
                h.contains('.') && !h.ends_with(".local") && !h.ends_with(".localhost")
            })
        {
            return Ok(None);
        }
        let p = u.path().to_lowercase();
        if mime.contains("dash+xml")
            || mime.contains("mpegurl")
            || p.ends_with(".m3u8") && !mime.contains("html")
        {
            let mut ua = PWSTR::null();
            args.Request()?
                .Headers()?
                .GetHeader(wvcore::w!("User-Agent"), &mut ua)?;
            let agent = take_pwstr(ua);
            return Ok(Some(Stream {
                url: addr,
                agent,
                choices: Value::Null,
                same_manifest: false,
            }));
        }
        Ok(None)
    }
}
pub fn find(parent: &WebviewWindow, page: &str, picks: &Value) -> R<Stream> {
    let src = online::http(page)?;
    let domain = src.host_str().unwrap_or_default().to_owned();
    if !matches!(
        domain.as_str(),
        "sansa.stravers.live" | "kurolesya.link" | "api.datavex.ws" | "tv-1-kinoserial.net"
    ) {
        return Err("Источник не поддерживается".into());
    }
    let label = format!("media-source-{}", ID.fetch_add(1, Ordering::Relaxed));
    let view = Temp(
        tauri::WebviewWindowBuilder::new(
            parent.app_handle(),
            label,
            tauri::WebviewUrl::External("about:blank".parse().unwrap()),
        )
        .visible(false)
        .focused(false)
        .incognito(true)
        .skip_taskbar(true)
        .inner_size(960., 540.)
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .on_download(|_, _| false)
        .on_navigation(move |u| {
            u.as_str() == "about:blank" || u.scheme() == "https" && u.host_str() == Some(&domain)
        })
        .initialization_script(
            r#"document.addEventListener('DOMContentLoaded',()=>{
    let tries=0;
    const timer=setInterval(()=>{
       if (++tries>14)clearInterval(timer);
       const v=document.querySelector('video');
       if(!v||v.mediaKeys||!v.paused)return;
       v.muted=true;v.play().then(()=>clearInterval(timer)).catch(()=>{});
    },400)
 },{once:true})"#,
        )
        .build()
        .map_err(|e| e.to_string())?,
    );
    let (tx, rx) = mpsc::sync_channel(8);
    let (setup, ready) = mpsc::channel();
    view.0
        .with_webview(move |v| {
            let init = || -> wvcore::Result<()> {
                unsafe {
                    let web = v.controller().CoreWebView2()?;
                    web.cast::<ICoreWebView2_8>()?.SetIsMuted(true)?;
                    web.Settings()?.SetAreDefaultScriptDialogsEnabled(false)?;
                    let mut token = 0;
                    web.add_PermissionRequested(
                        &PermissionRequestedEventHandler::create(Box::new(|_, a| {
                            if let Some(a) = a {
                                a.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?
                            }
                            Ok(())
                        })),
                        &mut token,
                    )?;
                    web.cast::<ICoreWebView2_2>()?
                        .add_WebResourceResponseReceived(
                            &WebResourceResponseReceivedEventHandler::create(Box::new(
                                move |_, a| {
                                    if let Some(a) = a {
                                        if let Ok(Some(url)) = candidate(a) {
                                            let _ = tx.try_send(url);
                                        }
                                    }
                                    Ok(())
                                },
                            )),
                            &mut token,
                        )?;
                    Ok(())
                }
            };
            let _ = setup.send(init().map_err(|e| e.to_string()));
        })
        .map_err(|e| e.to_string())?;
    ready
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| "Нет ответа WebView2")??;
    view.0.navigate(src).map_err(|e| e.to_string())?;
    let stop = Instant::now() + Duration::from_secs(9);
    while Instant::now() < stop {
        if parent.get_webview_window("main").is_none() {
            break;
        }
        if let Ok(mut u) = rx.recv_timeout(Duration::from_millis(200)) {
            if page.starts_with("https://api.datavex.ws/") {
                let mut needs_episode=false;
                let mut awaiting_video=false;
                let mut changed_menu=false;
                let mut retries=0;
                for _ in 0..14 {
                    std::thread::sleep(Duration::from_millis(320));
                    let (s,r)=mpsc::channel();
                    while let Ok(next)=rx.try_recv(){
                        if changed_menu && next.url!=u.url && !next.url.contains("audio") {
                            u=next;
                            awaiting_video=false;
                        }
                    }
                    let js=include_str!("series_menu.js").replace("__FORCE__",if needs_episode{"true"}else{"false"}).replace("__PICKS__",&picks.to_string());
                    view.0.eval_with_callback(js, move |x| {let _=s.send(x);}).map_err(|e|e.to_string())?;
                    let v:Value=serde_json::from_str(&r.recv_timeout(Duration::from_secs(2)).map_err(|_|"Нет ответа меню")?).unwrap_or_default();
                    if v["missing"].is_string(){continue}
                    if let Some(action)=v["changed"].as_str(){
                        changed_menu=true;
                        if action=="season"{
                            needs_episode=true;
                            awaiting_video=true;
                            continue;
                        }
                        if action=="episode"{
                            needs_episode=false;
                            awaiting_video=true;
                        }
                        if action=="voice"{u.same_manifest=true;}
                        let mut wait=Duration::from_secs(3);
                        for _ in 0..8{
                            let Ok(next)=rx.recv_timeout(wait) else {break};
                            wait=Duration::from_millis(350);
                            if next.url!=u.url && !next.url.contains("audio") {
                                u=next;
                                awaiting_video=false;
                            }
                        }
                        continue;
                    }
                    if awaiting_video{
                        retries+=1;
                        if retries==3 && v["episode"].is_object(){needs_episode=true;}
                        continue;
                    }
                    if v.as_object().is_some_and(|x|!x.is_empty()){
                        u.choices=v;
                        break;
                    }
                }
                if awaiting_video {return Err("Источник не загрузил выбранную серию. Попробуйте другой плеер.".into());}
                if picks
                    .as_object()
                    .is_some_and(|x| x.iter().any(|(k, v)| v != &u.choices[k]["active"]))
                {
                    return Err("Не удалось подтвердить серию".into());
                }
            }
            return Ok(u);
        }
    }
    Err("WebView2 не получил плейлист".into())
}
