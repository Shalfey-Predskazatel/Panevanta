use super::*;
use std::{fs::{self,File,OpenOptions},io::{Write,Read,BufReader,BufRead},os::windows::{process::CommandExt,fs::{OpenOptionsExt,MetadataExt},ffi::OsStrExt},process::{Command,Stdio,ChildStdin},time::{Instant,SystemTime,UNIX_EPOCH},sync::{Arc},thread};
fn err(e:impl std::fmt::Display)->String{e.to_string()}
fn root()->R<PathBuf>{
 let path=PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("Нет LOCALAPPDATA")?).join("Panevanta/Player/Buffer");
 fs::create_dir_all(&path).map_err(err)?;
 if fs::symlink_metadata(&path).map_err(err)?.file_attributes()&1024!=0{return Err("Недопустимая папка буфера".into())}
 Ok(path)
}
fn space()->R<()>{
 #[link(name="kernel32")]unsafe extern "system"{fn GetDiskFreeSpaceExW(path:*const u16,avail:*mut u64,total:*mut u64,free:*mut u64)->i32;}
 let path:Vec<_>=root()?.as_os_str().encode_wide().chain([0]).collect();let mut available=0u64;
 if unsafe{GetDiskFreeSpaceExW(path.as_ptr(),&mut available,std::ptr::null_mut(),std::ptr::null_mut())}==0||available<3*1024*1024*1024{return Err("На системном диске нужно сохранить 3 ГБ свободного места. Очистите буфер.".into())}Ok(())
}
pub fn clean(remove:bool)->R<usize>{
 let mut n=0;
 for dir in fs::read_dir(root()?).map_err(err)?.flatten(){
 let path=dir.path();let name=dir.file_name().to_string_lossy().to_string();
 if !name.strip_prefix("pv-").is_some_and(|s|s.parse::<u128>().is_ok())||dir.file_type().map_err(err)?.is_dir()==false||fs::symlink_metadata(&path).map_err(err)?.file_attributes()&1024!=0 {continue}
 let tag=path.join(".owner");
 if fs::read(&tag).ok().as_deref()!=Some(b"PanevantaPlayer-v1"){continue}
 n+=1;
 if remove{
 let _lock=OpenOptions::new().read(true).share_mode(0).open(&tag).map_err(|_|"Буфер используется другим плеером")?;
 for f in ["watch.mkv","clock.txt"]{let file=path.join(f);if file.exists(){fs::remove_file(file).map_err(err)?}}
 drop(_lock);fs::remove_file(&tag).map_err(err)?;fs::remove_dir(&path).map_err(err)?;
 }
 }
 Ok(n)
}
pub struct Buffer{
 pub source:String,folder:PathBuf,_lock:File,pipe:Option<ChildStdin>,worker:Option<thread::JoinHandle<()>>,result:Arc<Mutex<Option<R<()>>>>,
 clock:Option<File>,started:Instant,ready:f64,duration:f64,pub target:f64,waiting:bool,first:bool,loaded:bool,was_end:bool,last_load:Instant,pub failure:String,
}
impl Drop for Buffer{fn drop(&mut self){self.pipe.take();if let Some(t)=self.worker.take(){let _=t.join();}}}
impl Buffer{
 pub fn blocked(&self)->bool{self.waiting}
 pub fn start(mp:&Core,s:capture::Settings)->R<Self>{
 space()?;
 let source=mp.get("path");if !PathBuf::from(&source).is_file()||source.contains("Panevanta\\Player\\Buffer\\"){return Err("Выберите локальный видеофайл".into())}
 let val=|k:&str|mp.get(k).parse::<f64>().unwrap_or(0.);
 let duration=val("duration");if duration<=0.||val("height")<=0.{return Err("Дождитесь загрузки видео".into())}
 let rate=val("container-fps");let fps=if s.multiplier==1{0}else{let desired=if s.multiplier==9{60.}else{rate*s.multiplier as f64};[30,48,50,60,90,120].into_iter().find(|&n|n as f64>=desired.max(rate)-0.01).unwrap_or(120)};
 let h=if s.sr{((val("height")*s.scale as f64).min(4320.)/2.).round() as u32*2}else{0};
 let folder=root()?.join(format!("pv-{}",SystemTime::now().duration_since(UNIX_EPOCH).map_err(err)?.as_nanos()));
 fs::create_dir(&folder).map_err(err)?;
 let mut lock=OpenOptions::new().write(true).create_new(true).share_mode(1).open(folder.join(".owner")).map_err(err)?;
 lock.write_all(b"PanevantaPlayer-v1").map_err(err)?;
 let job=json!({"input":source,"folder":folder,"format":"hevc","container":"mkv","height":h,"fps":fps,"quality":1,"skipRepeats":crate::direct::SKIP_REPEATS.load(std::sync::atomic::Ordering::Relaxed),"settings":s});
 let mut child=Command::new(std::env::current_exe().map_err(err)?).arg("--export-worker").env("PANE_PARENT_PIPE","1").env("PANE_PLAYER_CACHE","1").creation_flags(0x08000000).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(err)?;
 let mut pipe=child.stdin.take().unwrap(); writeln!(pipe,"{job}").map_err(err)?;
 let result=Arc::new(Mutex::new(None));let output=result.clone();
 let worker=thread::spawn(move||{
 let mut message=None;let mut good=false;
 for line in BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok){
 if let Ok(v)=serde_json::from_str::<Value>(&line){if let Some(e)=v["error"].as_str(){message=Some(e.to_owned())}good|=v["path"].is_string()}
 }
 let ok=child.wait().is_ok_and(|s|s.success())&&good;
 *output.lock().unwrap()=Some(if ok{Ok(())}else{Err(message.unwrap_or("Обработка прервана".into()))});
 });
 Ok(Self{source,folder,_lock:lock,pipe:Some(pipe),worker:Some(worker),result,clock:None,started:Instant::now(),ready:0.,duration,target:val("time-pos"),waiting:true,first:true,loaded:false,was_end:false,last_load:Instant::now(),failure:String::new()})
 }
 pub fn seek(&mut self,mp:&Core,t:f64)->R<()>{
 self.target=t.clamp(0.,(self.duration-0.01).max(0.));
 if self.loaded&&self.ready>=self.duration {return mp.cmd(&["seek",&self.target.to_string(),"absolute+exact"])}
 self.waiting=true;self.first=self.target+1.<self.ready;self.loaded=false;
 mp.cmd(&["set","pause","yes"])
 }
 pub fn tick(&mut self,mp:&Core)->R<Value>{
 let result=self.result.lock().unwrap().clone();let done=matches!(result,Some(Ok(())));
 if let Some(Err(e))=result{if self.failure.is_empty(){self.failure=e}}
 if !done&&self.failure.is_empty(){if let Err(e)=space(){self.failure=e;self.pipe.take();}}
 if self.clock.is_none(){self.clock=File::open(self.folder.join("clock.txt")).ok()}
 if let Some(f)=self.clock.as_mut(){let mut s=String::new();let _=f.read_to_string(&mut s);
 for line in s.lines(){if let Some(t)=line.strip_prefix("out_time_us=").and_then(|s|s.parse::<f64>().ok()){self.ready=self.ready.max(t/1e6-1.5).min(self.duration)}}}
 if done{self.ready=self.duration}
 let pos=mp.get("time-pos").parse::<f64>().unwrap_or(self.target);
 let eof=mp.get("eof-reached")=="yes";
 if self.loaded && self.last_load.elapsed().as_millis()>800 && !self.waiting{
 if (!done&&pos+0.45>=self.ready)||(eof&&pos+1.<self.duration&&!self.was_end){
 self.target=pos;self.waiting=true;self.first=false;mp.cmd(&["set","pause","yes"])?;
 }
 self.was_end=eof;
 }
 let need=if self.first{2.}else{60.};
 let gap=(self.target+need).min(self.duration)-self.ready;
 if self.waiting&&self.failure.is_empty()&&(done||gap<=0.&&self.ready>=self.target+need){
 let path=self.folder.join("watch.mkv");let start=format!("start={:.4}",self.target);
 mp.cmd(&["loadfile",&path.to_string_lossy(),"replace","-1",&start])?;
 mp.cmd(&["set","pause","no"])?;
 self.loaded=true;self.waiting=false;self.first=false;self.was_end=false;self.last_load=Instant::now()
 }
 let speed=self.ready/self.started.elapsed().as_secs_f64().max(0.01);
 Ok(json!({"loading":self.loaded&&self.last_load.elapsed().as_millis()<500,"ready":self.ready,"duration":self.duration,"waiting":self.waiting,"done":done,"target":self.target,"error":self.failure,"eta":if speed>0.{Some((gap.max(0.)/speed).ceil())}else{None},"name":PathBuf::from(&self.source).file_name().unwrap_or_default().to_string_lossy()}))
 }
}