//! Render documentation from packaged frontend assets. Does not capture other windows.
use std::{path::PathBuf,time::Duration,sync::mpsc};
use serde_json::{json,Value};
use tauri::{WebviewUrl,WebviewWindowBuilder};
use webview2_com::{CapturePreviewCompletedHandler,Microsoft::Web::WebView2::Win32::*};
use windows::{core::HSTRING,Win32::UI::Shell::SHCreateStreamOnFileEx};

#[tauri::command]
fn preferences()->Value{
 json!({"settings":{"input":0,"multiplier":9,"height":1080,"quality":1,"sr":true,"scale":1.5,"hdr":false,"peak":0,"nr":false,"nrDetail":true,"nrResolution":480,"nrStyle":0,"nrPasses":1,"nrTone":100,"nrStructure":100,"nrSkin":100,"nrAutoMask":true,"nrUiCorrection":true,"streamer":false},"sourceModeScreen":true,"hotkey":"Shift+Alt+S","theme":if std::env::args().nth(1).unwrap().contains("light"){"light"}else{"dark"},"classicPalette":!std::env::args().nth(1).unwrap().contains("mono"),"metrics":true,"motion":true,"sound":true,"mainOnTop":false})
}
#[tauri::command]
fn sources()->Value { json!([[{"id":{"screen":true,"handle":1},"label":"Экран 1 · 2560 × 1600"}],{"id":{"screen":true,"handle":1},"revision":1}]) }
#[tauri::command]
fn nr_available()->bool{true}
#[tauri::command]
fn status_summary()->Value {json!({"phase":"idle","message":"ready","overlay":false})}
#[tauri::command]
fn status()->Value { status_summary() }
#[tauri::command]
fn panel_ready(){}
#[tauri::command]
fn palette_icon(){}
#[tauri::command]
fn sync_panel_focus(){}
#[tauri::command]
fn layout(){}
#[tauri::command]
fn export_adapter()->String{"NVIDIA GeForce RTX".into()}
#[tauri::command]
fn export_status()->Value{json!({"busy":false,"status":null})}
#[tauri::command]
fn control(action:String)->Value{
 match action.as_str(){"cache_count"=>json!(0),"init"=>json!({}),"status"=>Value::Null,_=>Value::Null}
}
fn main(){
 let args:Vec<_>=std::env::args().collect();
 let view=args[1].clone();
 let dir=PathBuf::from(&args[2]);
 let file=dir.join(format!("{view}.png"));
 let (url,width,height)=match view.as_str(){
    "screen"|"screen-light"|"screen-mono"|"screen-mono-light"=>("screen/index.html",1030.,865.),
    "screen-small"=>("screen/index.html",420.,650.),
    "player"|"player-light"=>("player/index.html",1130.,770.),
    "player-small"=>("player/index.html",730.,565.),
    "setup-screen"=>("setup/index.html",992.,658.),
    "setup-player"=>("setup/index.html?player",992.,658.),
    "setup-small"=>("setup/index.html?player&light",670.,490.),
    "setup-screen-light"=>("setup/index.html?light",992.,658.),
    "setup-player-light"=>("setup/index.html?player&light",992.,658.),
    "setup-en"=>("setup/index.html?en",992.,658.),
    "remove"=>("setup/index.html?player&remove",992.,658.),
    "cover"=>("index.html",1280.,640.),
    _=>panic!("Unknown view")
 };
 let ui=tauri::Builder::default().invoke_handler(tauri::generate_handler![preferences,sources,nr_available,status,status_summary,panel_ready,palette_icon,sync_panel_focus,layout,control,export_adapter,export_status])
 .setup(move|app|{
   let w=WebviewWindowBuilder::new(app,"main",WebviewUrl::App(url.into())).title("RTX Preview")
      .initialization_script(if view=="player-light"{"localStorage.theme='light'"}else{"localStorage.theme='dark'"})
      .visible(false).decorations(false).skip_taskbar(true).inner_size(width,height).build()?;
   let handle=app.handle().clone();
   std::thread::spawn(move||{
     let (tx,rx)=mpsc::channel::<bool>();
     std::thread::sleep(Duration::from_millis(1750));
     w.with_webview(move|v|unsafe{
         let api=v.controller().CoreWebView2().unwrap();
         let stream=SHCreateStreamOnFileEx(&HSTRING::from(file.as_os_str()),0x1011,0,true,None).unwrap();
         let done=CapturePreviewCompletedHandler::create(Box::new(move|result|{
           let _=tx.send(result.is_ok());
           Ok(())
         }));
         api.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,&stream,&done).unwrap();
     }).unwrap();
     let ok=rx.recv_timeout(Duration::from_secs(8)).unwrap_or(false);
     handle.exit(if ok{0}else{2});
   });
   Ok(())
 }).build(tauri::generate_context!()).unwrap();
 ui.run(|_,_|{});
}