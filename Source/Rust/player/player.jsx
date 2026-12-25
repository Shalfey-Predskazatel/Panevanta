import {useGlass} from '../frontend/src/lib/glass.js'
import React,{useEffect,useState,useRef} from 'react';
import {createRoot} from 'react-dom/client';
import {Heart,ClipboardPaste,ListVideo,Play,Pause,Rewind,FastForward,FolderOpen,Maximize,Volume2,VolumeX,Subtitles,AudioLines,Film,Layers,Scan,Sun,Moon,Sparkles,Minus,X,MonitorPlay,SlidersHorizontal,ChevronDown} from 'lucide-react';
const {core:{invoke},window:{getCurrentWindow}}=window.__TAURI__;
const win=getCurrentWindow();
const cmd=(action,value='',settings=null)=>invoke('control',{action,value:String(value),settings});
const defaults={sr:true,scale:1.5,hdr:false,peak:0,nr:false,nrStyle:0,nrResolution:480,nrPasses:1,multiplier:9,quality:1,height:1080};
const clock=n=>{const t=Math.floor(Math.max(0,Number(n)||0));return [t>=3600?Math.floor(t/3600):null,Math.floor(t/60)%60,t%60].filter(v=>v!==null).map(v=>String(v).padStart(2,'0')).join(':')};
function Icon({label,children,...props}){return <button data-hint={label} aria-label={label} {...props}>{children}</button>}
import {Check,Keyboard,ChartColumn,Link2,Trash2,Database, Crop,Palette,Bell,BellOff,ChevronLeft,ChevronRight} from 'lucide-react';
const Panel=React.createContext(null)
function Choice({label,k,items,settings,set}){
 const panel=React.useContext(Panel),value=settings[k];
 return <div className="choice"><small>{label}</small><button onClick={()=>panel({title:label,items,value,choose:v=>set(k,v)})}>{items.find(([v])=>v===value)?.[1]}<ChevronDown/></button></div>
}
const keys=[['Ctrl + O','Открыть файл'],['Ctrl + L','Открыть ссылку'],['Пробел','Пауза / продолжить'],['← / →','Перемотать 10 с'],['↑ / ↓','Громкость ±5%'],['M','Отключить звук'],['F','Полный экран'],['C','Вписать / заполнить'],['Z','Масштаб'],['X','Авто под экран'],['+ / −','Масштаб ±10%'],['0','Вписать целиком'],['A','Аудиодорожка'],['S','Субтитры'],['V','Скорость'],['I','Статистика'],['B','Подсветка'],['R','Эффекты RTX'],['F1','Горячие клавиши'],['Esc','Закрыть список / выйти']]
const speeds=[.5,.75,1,1.25,1.5,1.75,2].map(x=>[x,x+'×'])
function App(){
useGlass(true,'.shell button,.shell header,.shell .deck,.shell aside section,.shell .metrics')
const [panel,panelSet]=useState(null),[stats,stat]=useState(false),[glow,light]=useState(localStorage.ambient==='true'),[sound,bell]=useState(localStorage.sounds!=='false')
const transitioning=useRef(false),hoverAt=useRef(0),request=useRef(0)
function menu(next){request.current++;panelSet(next)}
function cue(type){if(sound&&!testing.current)cmd('cue',type).catch(()=>{})}
useEffect(()=>{if(!testing.current)localStorage.ambient=glow},[glow])
useEffect(()=>{localStorage.sounds=sound},[sound])
function speed(){menu({title:'Скорость',items:speeds,value:+m.speed||1,choose:v=>execute('speed',v)})}
async function tracks(k){
 const a=k==='aid',title=a?'Аудиодорожка':'Субтитры'
 menu({title,items:[],loading:true});const id=request.current
 try{const list=await cmd('tracks');if(request.current!==id)return
 const items=list.filter(t=>t.kind===(a?'audio':'sub')).map(t=>[t.id,[t.id,t.lang?.toUpperCase(),/[?&]|https?:|\.m3u8/i.test(t.title)?null:t.title,t.codec?.toUpperCase()].filter(Boolean).join(' · ')])
 const remote=a?net?.audioList:net?.subList
 const extra=(remote||[]).filter(t=>!list.some(l=>l.kind===(a?'audio':'sub')&&l.title===t.name))
 extra.forEach((t,i)=>items.push(['remote'+i,t.name]))
 if(!a&&items.length)items.unshift(['no','Отключить субтитры'])
 menu({title,items,value:(a?m.audio:m.sub)||'no',choose:v=>String(v).startsWith('remote')?execute(a?'online_voice':'online_sub',JSON.stringify(extra[+v.slice(6)])):execute(k,v)})
 }catch(e){menu(null);error(String(e))}
}
function help(){menu({title:'Горячие клавиши',help:true})}
const [dark,theme]=useState(localStorage.theme!=='light'),[m,show]=useState(null),[err,error]=useState(''),[drag,seek]=useState(null),[prefs,update]=useState(()=>({...defaults,...(()=>{try{return JSON.parse(localStorage.playerFx||'{}')}catch{return {}}})()})),[expanded,more]=useState(false);
const opened=useRef(false),testing=useRef(false),viewport=useRef(null),[full,fullscreen]=useState(false);
const [cover,setCover]=useState(false)
const [zoom,setZoom]=useState(100)
function applyZoom(n,fill=false){
 n=Math.max(25,Math.min(300,Math.round(n)||100))

 setCover(fill);setZoom(n);menu(null)
}
function toggleFit(){applyZoom(100,!cover)}
function autoScreen(){applyZoom(100,true);if(!full)wide()}
function zoomMenu(){menu({title:'Масштаб',zoom:true})}
const [net,setNet]=useState(null),[busyNet,busyLink]=useState(false),[link,setLink]=useState(''),[closing,closeAsk]=useState(false),[files,count]=useState(0),[cleaning,clean]=useState(false)
const [recovering,recover]=useState(null),lastStream=useRef(null),watchSeek=useRef(null),pending=useRef(null),seq=useRef(0),netSeq=useRef(0),cache=m?.cache
const refreshFiles=()=>cmd('cache_count').then(n=>count(n||0)).catch(e=>error(String(e)))
useEffect(()=>{refreshFiles();const ask=()=>{closeAsk(true);menu({title:'Буфер перед выходом',exit:true})}
window.addEventListener('buffer-close',ask);return()=>window.removeEventListener('buffer-close',ask)},[])
async function purge(mode){
 clean(true);error('')
 try{await cmd(mode);if(mode==='purge'){if(cache){show(null);opened.current=false}await refreshFiles();menu(null)}}catch(e){error(String(e));if(cache)show(null)}finally{clean(false)}
}
async function pasteLink(){
 try{
 const value=(await navigator.clipboard.readText()).trim()
 if(!/^https?:\/\//i.test(value)||/\s/.test(value))throw Error('В буфере нет ссылки на видео')
 new URL(value);setLink(value);error('')
 }catch(e){error(e?.message==='В буфере нет ссылки на видео'?e.message:'Вставьте ссылку в поле с помощью Ctrl + V')}
}
function linkPanel(){menu({title:'Открыть ссылку',link:true})}
async function selectVoice(name){
 const choices=net.choices.voice
 const pick={...net.picks,voice:name};delete pick.audioLanguage
 const audio=net.voices.find(a=>a.name===name)
 if(!audio)return online(net.url,net.q,true,net.provider,pick)
 const token=++netSeq.current
 busyLink(true);error('')
 try{
 await cmd('online_voice',JSON.stringify(audio))
 if(token!==netSeq.current)return
 const tracks=await cmd('tracks')
 if(!tracks.some(t=>t.kind==='audio'&&t.selected==='yes'&&t.title===name))throw Error('Источник не подтвердил смену озвучки')
 if(token!==netSeq.current)return
 if(audio.language)pick.audioLanguage=audio.language
 if(lastStream.current)lastStream.current.picks=pick
 setNet(old=>({...old,picks:pick,title:old.title.replace(choices.active,()=>name),choices:{...old.choices,voice:{...choices,active:name}}}))
 }catch(e){if(token===netSeq.current)error(String(e))}
 finally{if(token===netSeq.current)busyLink(false)}
}
async function switchQuality(q){
 menu(null)
 const list=(await cmd('tracks')).filter(x=>x.kind==='video'&&+x.height>0)
 const track=list.find(x=>+x.height===(q||Math.max(...net.sizes)))
 if(track&&list.length>1&&+m?.duration>0){await cmd('vid',track.id);if(lastStream.current)lastStream.current.q=q;setNet(n=>n&&({...n,q,height:+track.height}));return}
 return online(net.url,q,true,net.provider,net.picks)
}
async function online(url,q=0,change=false,provider='',picks={},resumeAt=null){
 const id=++netSeq.current
 if(resumeAt===null)recover(null)
 busyLink(true);error('')
 try{
 let catalogRows=null
 const page=new URL(url)
 const film=/^\/movie\/(\d{1,12})\/?$/.exec(page.pathname)
 if(film&&['kino.bz','www.kino.bz','on.kinohub.vip','kinohub.vip'].includes(page.hostname)){
   try{
     const api=new URL('https://api.kinobox.tv/api/players')
     api.searchParams.set('kinopoisk',film[1])
     api.searchParams.set('ts',String(Math.floor(Math.random()*10000)))
     const response=await fetch(api,{credentials:'omit',redirect:'error',signal:AbortSignal.timeout(8500)})
     if(response.ok){
       const obj=await response.json()
       const rows=Array.isArray(obj)?obj:obj.data
       if(Array.isArray(rows)){
         catalogRows=rows.slice(0,32).flatMap(row=>{
           if(!row||typeof row!=='object')return []
           const type=String(row.type||'').slice(0,30)
           const media=[row.streamUrl,row.hlsUrl,row.videoUrl,row.file,row.url].filter(x=>typeof x==='string'&&/^https:\/\/[^?#]+\.(?:m3u8|mp4|webm)(?:[?#]|$)/i.test(x))
           return [...media,row.iframeUrl].filter(x=>typeof x==='string'&&x.length<8192).map(iframeUrl=>({iframeUrl,type}))
         })
       }
     }
   }catch{}
 }
 if(id!==netSeq.current)return
 const sources=[...new Set((catalogRows||[]).map(x=>x.type).filter(Boolean))]
 if(provider){catalogRows=catalogRows?.filter(x=>x.type===provider);if(!catalogRows?.length)throw Error('Плеер недоступен')}
 const data=await invoke('resolve_video',{url,quality:q,catalogRows,picks})
 const actual=catalogRows?.find(x=>{try{return new URL(x.iframeUrl).hostname===data.provider}catch{return false}})?.type||provider
 if(actual)data.title=[actual,data.choices?.season?.active,data.choices?.episode?.active,data.choices?.voice?.active].filter(Boolean).join(' · ')
 if(id!==netSeq.current)return

 const current=change||resumeAt!==null?await cmd('status'):null
 if(resumeAt!==null&&current?.seeking!=='yes'&&+current?.time>resumeAt+1){recover(null);return}
 if(id!==netSeq.current)return
 watchSeek.current=null;await cmd('online',JSON.stringify({...data,start:resumeAt??(+current?.time||0),paused:current?.paused==='yes'}))
 await restoreAudio()
 if(id!==netSeq.current)return
 if(resumeAt!==null)watchSeek.current={target:resumeAt,steps:0,previous:resumeAt,after:performance.now()+24000,retried:true}
 lastStream.current=data.provider?{url,q,provider:actual,picks}:null;const voices=[]
 if(actual&&data.choices?.voice){
 for(const name of data.choices.voice.names){
 const lang=/^укр/i.test(name)?'uk':/^рус/i.test(name)?'ru':''
 const list=data.renditions||[]
 const track=name===data.choices.voice.active?list.find(a=>a.url===data.audio):[...list].reverse().find(a=>a.name===name||(lang&&a.language?.startsWith(lang)))
 if(track)voices.push({...track,name})
 }
 }
 const langName=code=>{try{return new Intl.DisplayNames(['ru'],{type:'language'}).of(code.replace(/-orig$/,''))||code}catch{return code}}
 const subList=(data.captions||[]).map(t=>({...t,name:[langName(t.language),t.language.endsWith('-orig')?'оригинал':'',t.auto?'авто':''].filter(Boolean).join(' · ')}))
 const order=t=>({ru:0,en:1,ja:2,uk:3}[t.language.split('-')[0]]??4)+(t.auto?10:0)
 subList.sort((a,b)=>order(a)-order(b)||a.name.localeCompare(b.name,'ru'))
 const audioList=[]
 const langs=new Set()
 if(!actual)for(const t of [...(data.renditions||[])].reverse()){
 const code=t.language||'und'
 if(code==='und'&&!data.audio)continue
 if(langs.has(code))continue
 langs.add(code)
 if(t.url!==data.audio)audioList.push({...t,name:langName(code)||'Аудио'})
 }
 if(!change&&resumeAt===null){setZoom(100);setCover(false)}
 setNet({url,subList,audioList,voices,sources,provider:actual,picks,choices:data.choices||{},title:data.title||'Онлайн',sizes:data.sizes||[],height:data.height,q});opened.current=true;pending.current=null;seek(null);menu(null);await poll()
 }catch(e){if(id===netSeq.current){recover(null);error(picks.voice?'Не удалось загрузить озвучку «'+picks.voice+'». '+String(e):String(e))}}finally{if(id===netSeq.current)busyLink(false)}
}
const commitSeek=async n=>{
 const target=Math.max(0,Math.min(+m.duration||0,+n)),id=++seq.current
 if(busyNet){netSeq.current++;busyLink(false)}recover(null);pending.current={id,target,sent:false};seek(target)
 try{watchSeek.current=null;await cmd(lastStream.current?'online_seek':'seek',target)
 if(lastStream.current&&id===seq.current&&m.paused!=='yes')watchSeek.current={target,steps:0,previous:target,after:performance.now()+7000}
 if(pending.current?.id===id){pending.current.sent=true;pending.current.deadline=performance.now()+3500;await poll()}
 }catch(e){if(id===seq.current){pending.current=null;seek(null);error(String(e))}}
}
const startCache=async()=>{await execute('buffer_start','',prefs);refreshFiles()}
const progress=cache&&<div className="buffer-info" role="status">
<b>{cache.error?'Обработка остановлена':cache.waiting?'Идёт буферизация…':cache.done?'Видео обработано':'Предварительная обработка'}</b>
<span>{clock(cache.ready)} / {clock(cache.duration)} · {Math.floor(100*cache.ready/cache.duration)}%</span>
<div><i style={{width:100*cache.ready/cache.duration+'%'}}/></div>
{cache.error?<small>{cache.error}</small>:cache.waiting&&<small>{cache.eta==null?'Оцениваю время…':cache.eta>=60?'До продолжения ≈ '+Math.ceil(cache.eta/60)+' мин':'До продолжения ≈ '+Math.max(1,cache.eta)+' с'}</small>}</div>

const live=!!m?.name;
const restored=useRef(false)
useEffect(()=>{
 if(!live||!+m.width||restored.current||testing.current||m.cache)return
 restored.current=true
 if(localStorage.play_mode==='apply'&&!m.fx)execute('apply','',prefs)
},[live,m?.width,m?.cache])
const zoomControls=<><Icon label="Масштаб · Z" className="zoom-value" onClick={zoomMenu} disabled={!live}>{cover?'Авто':zoom+'%'}<ChevronDown/></Icon><Icon label="Авто под экран · X" className="auto-screen" onClick={autoScreen} disabled={!live}><Scan/>Авто под экран</Icon></>
useEffect(()=>{cmd('ambient',glow&&full&&!cover).catch(()=>{})},[glow,full,cover])
const wide=async()=>{if(transitioning.current||document.hidden)return;transitioning.current=true;menu(null);cue('full')
const reduce=matchMedia('(prefers-reduced-motion: reduce)').matches
const bars=[...document.querySelectorAll('header,.deck,aside')],next=()=>new Promise(r=>requestAnimationFrame(r))
try{
 if(!reduce)await Promise.all(bars.map((el,i)=>el.animate([{opacity:1,transform:'none'},{opacity:0,transform:['translateY(-10px)','translateY(10px)','translateX(10px)'][i]}],{duration:115,easing:'ease-in',fill:'forwards'}).finished))
 if(!document.hasFocus())return
 await cmd('fullscreen',!full);fullscreen(!full);await next();await next()
} catch(e){error(String(e))}
finally{
 transitioning.current=false;window.dispatchEvent(new Event('resize'))
 bars.forEach((el,i)=>{el.getAnimations().forEach(a=>a.cancel());if(!reduce)el.animate([{opacity:0,transform:['translateY(-10px)','translateY(10px)','translateX(10px)'][i]},{opacity:1,transform:'none'}],{duration:245,easing:'cubic-bezier(.17,.8,.24,1)'})})
}};
useEffect(()=>{
 let alive=true;const refresh=()=>win.isMaximized?.().then(v=>{if(alive)document.documentElement.dataset.flat=String(v||full)}).catch(()=>{})
 refresh();window.addEventListener('resize',refresh);return()=>{alive=false;window.removeEventListener('resize',refresh)}
},[full])
useEffect(()=>{
 if(!glow||!full||cover||!m?.width)return
 let alive=true,pending=false
 const tick=async()=>{if(pending||document.hidden)return;pending=true
 try{const c=await cmd('lights');if(alive&&c)viewport.current?.querySelectorAll('.ambient i').forEach((el,i)=>el.style.backgroundColor='#'+c[i].toString(16).padStart(6,'0'))}catch{}finally{pending=false}}
 tick();const timer=setInterval(tick,70);return()=>{alive=false;clearInterval(timer)}
},[glow,!!m?.width,cover,full])
const [displayOn,setDisplayOn]=useState(localStorage.pvDisplay==='true')
const [brightness,displayValue]=useState(null),[displayError,displayProblem]=useState(''),[displayBusy,displayWorking]=useState(false)
const appliedBrightness=useRef(null)
useEffect(()=>{
 let live=true
 if(displayOn){displayProblem('');displayValue(null);invoke('display_brightness',{level:null}).then(v=>{if(live){appliedBrightness.current=v;displayValue(v)}}).catch(e=>{if(live)displayProblem(String(e))})}
 return ()=>{live=false}
},[displayOn,full])
async function applyDisplay(e){
 const level=Number(e.currentTarget.value)
 if(level===appliedBrightness.current||displayBusy)return
 displayWorking(true)
 try{appliedBrightness.current=await invoke('display_brightness',{level});displayProblem('')}
 catch(e){displayProblem(String(e));displayValue(appliedBrightness.current)}
 finally{displayWorking(false)}
}
const displaySlider=displayOn&&brightness!=null&&<label className="cinema-volume display-light"><Sun/><input aria-label="Яркость дисплея" type="range" min="0" max="100" disabled={displayBusy} value={brightness} style={{'--fill':brightness+'%'}} onChange={e=>displayValue(+e.target.value)} onPointerUp={applyDisplay} onKeyUp={applyDisplay} onBlur={applyDisplay}/><output>{brightness}%</output></label>
const [skipRepeats,setSkipRepeats]=useState(localStorage.pvSkipRepeats==='true')
useEffect(()=>{if(!testing.current)cmd('skip_repeats',skipRepeats).catch(e=>error(String(e)))},[skipRepeats])
const [vivid,setVivid]=useState(localStorage.pvColor!=='natural')
useEffect(()=>{
 if(!live)return
 cmd('color_mode',vivid&&!m.hdr?'vivid':'natural').catch(e=>error(String(e)))
},[live,m?.name,m?.hdr,vivid])
const active=!!m?.fx,working=useRef(false);
React.useLayoutEffect(()=>{
 const stage=viewport.current;
 let raf;
 const sync=()=>{
 cancelAnimationFrame(raf);
 raf=requestAnimationFrame(()=>{
 if(transitioning.current)return;
 const r=stage.getBoundingClientRect(),d=window.devicePixelRatio;
 const px=n=>Math.round(n*d);
 if(!r.width||!r.height)return
 const scale=+m?.width>0&&+m?.height>0?Math.min(16384/Math.max(m.width,m.height),cover?Math.max(r.width/m.width,r.height/m.height):Math.min(r.width/m.width,r.height/m.height)*zoom/100):0;
 const width=scale?px(m.width*scale):px(r.width),height=scale?px(m.height*scale):px(r.height);
 const x=px(r.left)+Math.floor((px(r.width)-width)/2),y=px(r.top)+Math.floor((px(r.height)-height)/2);
 const viewW=Math.min(width,px(r.width)),viewH=Math.min(height,px(r.height))
 invoke('layout',{x,y,width,height,viewW,viewH,cropX:Math.ceil((width-viewW)/2),cropY:Math.ceil((height-viewH)/2),radius:full?0:px(18),visible:live&&!!m?.width}).catch(e=>error(String(e)))});
 };
 const observer=new ResizeObserver(sync);observer.observe(stage);
 window.addEventListener('resize',sync);sync();
 return ()=>{cancelAnimationFrame(raf);observer.disconnect();window.removeEventListener('resize',sync)};
},[live,m?.width,m?.height,full,cover,zoom,!!panel,stats]);
const execute=async(a,v,s)=>{try{error('');await cmd(a,v,s)
if(!testing.current){
 if(a==='volume'||a==='speed')localStorage['play_'+a]=String(v)
 if(a==='mute'){const state=await cmd('status');if(state?.mute)localStorage.play_mute=state.mute}
 if(a==='apply'||a==='off')localStorage.play_mode=a
}
await poll() }catch(e){error(a==='online_sub'?'Сайт не отдал субтитры. Выберите другую дорожку или повторите позже.':a==='online_voice'?'Не удалось загрузить аудиодорожку. Попробуйте другую.':String(e))}};
const poll=async()=>{if(working.current)return;working.current=true;try{const next=await cmd('status');
if(next?.cache){next.name=next.cache.name;next.duration=next.cache.duration;if(next.cache.waiting||next.cache.loading)next.time=next.cache.target}
const w=watchSeek.current
if(w&&next&&lastStream.current){
 const t=+next.time
 if(next.paused==='yes'||(t>w.target-10&&t<w.target+10&&next.seeking!=='yes'&&Math.abs(t-w.previous)>.01&&++w.steps>=3)){watchSeek.current=null;recover(null)}
 else if(performance.now()>w.after){
 watchSeek.current=null
 if(w.retried){recover(null);if(!t||next.seeking==='yes'||w.steps<3)error('Источник не отвечает. Повторите переход или смените плеер.')}
 else if(next.seeking==='yes'||Math.abs(t-w.target)<10){recover({target:w.target,duration:+next.duration})
 const {url,q,provider,picks}=lastStream.current
 void online(url,q,false,provider,picks,w.target)
 }
 }
}
if(w&&next)w.previous=+next.time
if(next&&pending.current?.sent){
 const p=pending.current
 if((next.seeking!=='yes'&&Math.abs(+next.time-p.target)<1.8)||performance.now()>p.deadline){pending.current=null;seek(null)}
}
show(prev=>prev&&next&&Object.keys(next).every(k=>next[k]===prev[k])?prev:next)}catch(e){error(String(e))}finally{working.current=false}};
async function restoreAudio(){
 if(testing.current)return
 const {play_speed:s,play_volume:v,play_mute:u}=localStorage
 if(u==='yes'||u==='no')await cmd('mute_set',u)
 if(v!=null&&+v>=0&&+v<=100)await cmd('volume',+v)
 if(speeds.some(([x])=>x===+s))await cmd('speed',+s)
}
const open=async p=>{try{const path=p||await invoke('pick');if(path){setZoom(100);setCover(false);restored.current=false;netSeq.current++;busyLink(false);lastStream.current=null;watchSeek.current=null;recover(null);setNet(null);pending.current=null;seek(null);menu(null);opened.current=true;await execute('open',path);await restoreAudio()}}catch(e){error(String(e))}};
useEffect(()=>{document.documentElement.dataset.theme=localStorage.theme=dark?'dark':'light'},[dark]);
useEffect(()=>{
cmd('init').then(info=>{if(info?.testing){testing.current=true;light(false);update(defaults)}if(info?.path)open(info.path);if(info?.url)online(info.url)}).catch(e=>error(String(e)));
let lastFile='',lastTime=-Infinity
const videoDrop=win.listen('video-file-drop',({payload:path})=>{
 if(typeof path!=='string'||!path)return
 const now=performance.now()
 if(path===lastFile&&now-lastTime<350)return
 lastFile=path;lastTime=now
 open(path)
})
const timer=setInterval(()=>{if(opened.current)poll()},400);
return ()=>{clearInterval(timer);videoDrop.then(f=>f())}
},[]);
useEffect(()=>{const key=e=>{
if(e.altKey||e.code==='Tab'||e.code==='AltLeft'||e.code==='AltRight'||e.isComposing)return
if(e.target.closest('input[type=url]')&&e.code!=='Escape')return
if(e.ctrlKey&&e.code==='KeyL'){e.preventDefault();linkPanel();return}
if(e.code==='Escape'&&panel){menu(null);return}
if(e.ctrlKey&&e.code!=='KeyO'||e.altKey||e.metaKey)return;
if(e.code==='F1'){e.preventDefault();help();return}
if(e.code==='Escape'&&full){wide();return}
if(e.target.closest('select,input[type=number]'))return;
if(e.code==='Space'&&e.target.closest('button')&&e.target.matches(':focus-visible'))return;
if(e.ctrlKey&&e.code==='KeyO'){e.preventDefault();open();return}
if(e.code==='KeyI'){menu(null);stat(v=>!v)}
if(e.code==='KeyC'&&!e.repeat)toggleFit()
if(e.code==='KeyZ'&&!e.repeat)zoomMenu()
if(e.code==='KeyX'&&!e.repeat)autoScreen()
if(['Equal','NumpadAdd','Minus','NumpadSubtract','Digit0','Numpad0'].includes(e.code)){e.preventDefault();applyZoom(e.code.endsWith('0')?100:zoom+(['Equal','NumpadAdd'].includes(e.code)?10:-10))}
if(e.code==='KeyB')light(v=>!v)
if(!live)return;
if(e.code==='KeyA')tracks('aid')
if(e.code==='KeyS')tracks('sid')
if(e.code==='KeyV')speed()
if(e.code==='KeyM')execute('mute')
if(!cache&&e.code==='KeyR')execute(active?'off':'apply','',prefs)
if(!e.target.closest('input')&&['ArrowDown','ArrowUp'].includes(e.code)){e.preventDefault();execute('volume',Math.max(0,Math.min(100,+m.volume+(e.code==='ArrowUp'?5:-5))))}
if(e.code==='Space'){e.preventDefault();if(!cache?.waiting)execute('pause')}
if(e.code==='KeyF'&&!e.repeat)wide();
if(!e.target.closest('input')&&(e.code==='ArrowRight'||e.code==='ArrowLeft'))jump(e.code==='ArrowRight'?10:-10)};
window.onkeydown=key;return ()=>window.onkeydown=null});
function set(k,v){const n={...prefs,[k]:v};if(!testing.current)localStorage.playerFx=JSON.stringify(n);update(n);if(active)execute(n.sr||n.nr||n.hdr||n.multiplier!==1?'apply':'off','',n)}
const jump=d=>commitSeek((pending.current?.target??+m.time)+d);
const choice=(k,label,items)=><Choice {...{k,label,items,set,settings:prefs}}/>;
const errText=err||m?.error||(m?.phase==='error'?m.message:'');
const paused=m?.paused==='yes'||m?.ended;
function feedback(e){
 const b=e.target.closest('button:enabled');if(!b||b.matches('.transport button:last-child'))return
 const title=b.getAttribute('aria-label')||''
 if(b.hasAttribute('aria-checked'))cue(b.getAttribute('aria-checked')==='true'?'off':'on')
 else if(b.hasAttribute('aria-expanded'))cue(expanded?'collapse':'expand')
 else cue(title.includes('тему')?'theme':title.includes('клавиши')?'keys':title.includes('Статистика')?'stats':title.includes('Звуки')?'sound':title==='Свернуть'?'min':title==='Развернуть'?'max':title==='Пауза'?'pause':title==='Смотреть'?'play':'select')
}
const telemetry=stats&&live&&<div className="stats">{[['Источник',(+m.sourceFps||0).toFixed(2)],['Вход',paused?'—':(+m.inputFps||0).toFixed(1)],['Вывод',paused?'—':(+(active?m.fps:m.inputFps)||0).toFixed(1)],['Повторы',active?m.duplicates:'—'],['Потери',m.drops||0],['Синхр.',Math.round((+m.sync||0)*1000)+' мс']].map(([title,v],i)=><div key={title}><small>{title}</small><b>{v}{i<3&&<em> FPS</em>}</b></div>)}</div>
const mediaOptions=net?<>{net.sources.length>0&&<button disabled={busyNet} onClick={()=>menu({title:'Плеер',value:net.provider,items:[['','Авто'],...net.sources.map(s=>[s,s])],choose:v=>{menu(null);online(net.url,net.q,false,v)}})}>Плеер · {net.provider||'Авто'}<ChevronDown/></button>}
{Object.entries({season:'Сезон',episode:'Серия',voice:'Озвучка'}).map(([k,label])=>{
const opt=net.choices[k];if(!opt?.names?.length)return null
return <button key={k} disabled={busyNet||opt.names.length===1} onClick={()=>menu({title:label,value:opt.active,items:opt.names.map(s=>[s,s]),choose:v=>{menu(null);const pick={...net.picks,[k]:v};if(k==='season'){delete pick.episode;delete pick.voice;delete pick.audioLanguage}if(k==='voice')return selectVoice(v);online(net.url,net.q,false,net.provider,pick)}})}>{label} · {opt.active}<ChevronDown/></button>})}
<button onClick={()=>tracks('aid')}>Аудиодорожка<ChevronDown/></button><button onClick={linkPanel}><Link2/>Другая ссылка</button>{net.sizes.length>0&&<button disabled={busyNet} onClick={()=>menu({title:'Качество видео',value:net.q,items:[[0,'Авто'],...net.sizes.map(h=>[h,h+'p'])],choose:v=>{menu(null);switchQuality(v).catch(e=>error(String(e)))}})}>{busyNet?'Открываю…':'Качество · '+(m?.height?m.height+'p':'Авто')}<ChevronDown/></button>}</>:null
return <Panel.Provider value={menu}><div className={'shell'+(full?' cinema':'')+(panel?' chooser':'')} onPointerDown={e=>{if(panel&&!e.target.closest('aside,button'))menu(null)}} onClickCapture={feedback} onPointerOver={e=>{if(!e.target.closest('.scrolling')&&e.target.closest('button:enabled')&&!e.target.closest('button').contains(e.relatedTarget)&&performance.now()-hoverAt.current>300){hoverAt.current=performance.now();cue('hover')}}}>
<header data-tauri-drag-region=""><img className="player-mark" src="brand.png" alt="" draggable="false" width="42" height="42"/><div aria-label="RTX Video Player"><b>RTX Video</b><small>PLAYER</small></div><span/>
<Icon className="pv-boosty" label="Поддержать Shalfey-Predskazatel на Boosty" onClick={()=>invoke('open_boosty').catch(e=>error(String(e)))}><Heart fill="currentColor"/><span>Boosty</span></Icon>
<Icon label="Открыть ссылку · Ctrl + L" onClick={linkPanel}><Link2/></Icon><Icon label="Подсветка полей на полном экране · B" aria-pressed={glow} onClick={()=>light(!glow)}><Palette/></Icon>
<Icon label="Статистика · I" aria-pressed={stats} onClick={()=>{menu(null);stat(!stats)}}><ChartColumn/></Icon>
<Icon label="Горячие клавиши · F1" onClick={help}><Keyboard/></Icon>
<Icon label="Звуки интерфейса" onClick={()=>bell(!sound)}>{sound?<Bell/>:<BellOff/>}</Icon>
<Icon label="Сменить тему"  onClick={()=>theme(!dark)}>{dark?<Sun/>:<Moon/>}</Icon><Icon label="Свернуть" onClick={()=>win.minimize()}><Minus/></Icon><Icon label="Развернуть" onClick={()=>win.toggleMaximize()}><Maximize/></Icon><Icon label="Закрыть плеер" onClick={()=>win.close()}><X/></Icon></header>
<main>
<div className={m?.width?"stage playing":"stage"} ref={viewport}>{glow&&full&&!cover&&live&&<div className="ambient"><i/><i/><i/><i/></div>}
{!m?.width&&<button className="drop" onClick={()=>open()}><MonitorPlay/><b>{live?'Открываю видео…':'Открыть видео'}</b><small>Перетащите файл сюда или нажмите Ctrl + O</small></button>}
</div>
<section className="deck">{full&&progress}
{full&&telemetry}
<div className="name"><div className="poster"><Film/></div><div><strong>{net?.title||m?.name||'Откройте видео'}</strong>
<small>{live?[m.width&&m.width+' × '+m.height,m.hw&&m.hw!=='no'?m.hw.toUpperCase():'CPU'].filter(Boolean).join('   ·   '):'Видео и аудио'}</small></div>
{!full&&zoomControls}<Icon className="primary" label="Открыть файл · Ctrl + O" onClick={()=>open()}><FolderOpen/></Icon></div>
<fieldset disabled={!live}>
<input style={{'--fill':Math.min(100,100*(drag??recovering?.target??(+m?.time||0))/(recovering?.duration||+m?.duration||1))+'%'}} aria-label="Позиция" type="range" min="0" max={recovering?.duration||+m?.duration||1} step=".1" value={drag??recovering?.target??(+m?.time||0)} onPointerDown={e=>{pending.current=null;e.currentTarget.setPointerCapture(e.pointerId)}} onInput={e=>seek(+e.target.value)} onPointerUp={e=>{commitSeek(e.target.value)}} onPointerCancel={()=>seek(null)} onKeyUp={e=>{if(['ArrowLeft','ArrowRight','ArrowUp','ArrowDown','Home','End','PageUp','PageDown'].includes(e.code))commitSeek(e.target.value)}}/>
<div className="times"><span>{clock(drag??recovering?.target??m?.time)}</span>{recovering&&<span role="status">Подключаюсь к позиции {clock(recovering.target)}…</span>}<span>{clock(recovering?.duration||m?.duration)}</span></div>
<div className="transport">
<Icon label="Звук" onClick={()=>execute('mute')}>{m?.mute==='yes'?<VolumeX/>:<Volume2/>}</Icon>
{full&&<label className="cinema-volume"><input type="range" aria-label="Громкость" min="0" max="100" style={{'--fill':(+m?.volume||0)+'%'}} value={+m?.volume||0} onChange={e=>execute('volume',e.target.value)}/><output>{Math.round(+m?.volume||0)}%</output></label>}
<Icon label="Назад 10 секунд" onClick={()=>jump(-10)}><ChevronLeft/></Icon>
<Icon disabled={!!cache?.waiting} className="primary play" label={m?.ended?'Смотреть сначала':paused?'Смотреть':'Пауза'} onClick={()=>execute('pause')}>{paused||!live?<Play/>:<Pause/>}</Icon>
<Icon label="Вперёд 10 секунд" onClick={()=>jump(10)}><ChevronRight/></Icon>
{full&&displaySlider}{full&&net&&<Icon label="Сезон, серия и озвучка" onClick={()=>menu({title:'Серии и дорожки',media:true})}><ListVideo/></Icon>}{full&&zoomControls}<Icon className="fit-mode" label={cover?'Вписать целиком · C':'Заполнить с обрезкой · C'} aria-pressed={cover} onClick={toggleFit}><Crop/>{cover?'Заполнить':zoom===100?'Вписать':zoom+'%'}</Icon>
<Icon label={full?"Выйти из полноэкранного режима":"На весь экран"} onClick={wide}><Maximize/></Icon></div>
<div className="mix"><input style={{'--fill':(+m?.volume||0)+'%'}} type="range" aria-label="Громкость" min="0" max="100" value={+m?.volume||0} onChange={e=>execute('volume',e.target.value)}/>
<output>{Math.round(+m?.volume||0)}%</output>
<Icon label="Аудиодорожка · A" onClick={()=>tracks('aid')}><AudioLines/>{m?.audio||'–'}<ChevronDown/></Icon>
<Icon label="Субтитры · S" onClick={()=>tracks('sid')}><Subtitles/>{m?.sub==='no'?'–':m?.sub||'–'}<ChevronDown/></Icon>
<Icon label="Скорость · V" onClick={speed}>{+m?.speed||1}×<ChevronDown/></Icon></div>
</fieldset></section>
<aside onScroll={e=>{const el=e.currentTarget;el.classList.add('scrolling');clearTimeout(el.scrollEnd);el.scrollEnd=setTimeout(()=>el.classList.remove('scrolling'),140)}}>{!full&&stats&&!panel&&<section className="metrics"><h2><ChartColumn/>Статистика</h2>{telemetry||<small>Откройте видео</small>}{live&&<div className="format-info"><span>{m.width} × {m.height}</span><span>{m.codec?.split(/[ /]/)[0]||'Видео'}</span><span>{m.hw&&m.hw!=='no'?'GPU':'CPU'}</span></div>}</section>}{panel?<section className="options" key={panel.title}><h2><button aria-label="Назад" onClick={()=>menu(null)}><ChevronLeft/></button>{panel.title}</h2>
 {panel.media?<div className="buffer-card">{mediaOptions}<button onClick={()=>tracks('sid')}><Subtitles/>Субтитры<ChevronDown/></button></div>:panel.exit?<><p>Есть файлы буфера. Удалить их перед выходом? Обработка остановится.</p><button disabled={cleaning} className="primary" onClick={()=>purge('exit_delete')}>Удалить и выйти</button><button disabled={cleaning} onClick={()=>purge('exit_keep')}>Оставить и выйти</button><button disabled={cleaning} onClick={()=>menu(null)}>Отмена</button>{err&&<p role="alert">{err}</p>}</>:panel.link?<><form className="link-form" onSubmit={e=>{e.preventDefault();online(link.trim())}}><input aria-label="Ссылка на видео" type="url" placeholder="https://…" autoFocus required value={link} onChange={e=>setLink(e.target.value)}/><button type="button" onClick={pasteLink} disabled={busyNet}><ClipboardPaste/>Вставить из буфера</button><button className="primary" disabled={busyNet}>{busyNet?'Поиск потока…':'Смотреть'}</button></form>{err&&<p role="alert">{err}</p>}</>:panel.zoom?<><form className="zoom-form" onSubmit={e=>{e.preventDefault();applyZoom(+e.currentTarget.elements.percent.value)}}><input aria-label="Масштаб в процентах" name="percent" type="number" required min="25" max="300" defaultValue={zoom}/><span>%</span><button>Применить</button></form><button onClick={autoScreen}><Scan/>Авто под экран</button>{[50,75,90,100,110,125,150,175,200,250,300].map(n=><button key={n} aria-pressed={!cover&&zoom===n} onClick={()=>applyZoom(n)}>{n===100?'100% · Вписать целиком':n+'%'}{!cover&&zoom===n&&<Check/>}</button>)}</>:panel.help?keys.map(([k,v])=><div key={k}><kbd>{k}</kbd>{v}</div>):panel.items.length?panel.items.map(([v,t])=><button key={v} aria-pressed={v===panel.value} onClick={()=>{panel.choose(v);menu(null)}}>{t}{v===panel.value&&<Check/>}</button>):panel.loading?'Загрузка…':'Дорожек нет'}</section>:<>{errText&&<p role="alert">{errText}</p>}
<section className="buffer-card">
{net?mediaOptions:cache?<>{progress}<button onClick={()=>execute('buffer_stop')}>Вернуться к исходнику</button></>:<button className="cache-start" disabled={!live||cleaning} onClick={startCache}><Database/>Предобработка видео</button>}
<button disabled={cleaning} onClick={()=>purge('purge')}><Trash2/>{cleaning?'Очистка…':'Очистить буфер'}{files>0?' · '+files:''}</button>
</section>
<section hidden={!!cache}>
<h2><SlidersHorizontal/>Обработка видео</h2><div className="mode"><button className={!active?'primary':''} onClick={()=>execute('off')}>Оригинал</button><button disabled={!live} className={active?'primary':''} onClick={()=>execute('apply','',prefs)}>Эффекты RTX</button></div>
<button className="row color-mode" aria-pressed={vivid} onClick={()=>{if(!testing.current)localStorage.pvColor=vivid?'natural':'vivid';setVivid(!vivid)}}><Sun/>Цвет · {m?.hdr?'RTX HDR':vivid?'Насыщенный':'Естественный'}</button>
{[[Scan,'RTX Super Resolution','sr'],[Layers,'Генерация кадров','multiplier'],[Sun,'RTX HDR','hdr'],[Sparkles,'DLSS 5 · Neural Rendering','nr']].map(([I,title,k])=>{
const fg=k==='multiplier',on=fg?prefs[k]!==1:prefs[k];
return <button key={k} className="row" role="switch" aria-checked={on} onClick={()=>set(k,fg?(on?1:9):!on)}><I/>{title}<small>{on?(fg?(prefs[k]===9?'60 FPS':prefs[k]+'×'):k==='sr'?prefs.scale+'×':k==='hdr'?(prefs.peak||'Авто'):['A','B','C'][prefs.nrStyle]):''}</small><i/></button>
})}
<button className="row details" aria-expanded={expanded} onClick={()=>more(!expanded)}><SlidersHorizontal/>Дополнительно<ChevronDown/></button>
<button className="row" role="switch" aria-describedby="skip-warning" aria-checked={skipRepeats} onClick={()=>{localStorage.pvSkipRepeats=String(!skipRepeats);setSkipRepeats(!skipRepeats)}}><Layers/>Пропуск повторов<small>{skipRepeats?'Авто':'Выкл.'}</small><i/></button>
<p id="skip-warning" style={{fontSize:12,lineHeight:1.45,margin:'0 7px 8px',color:'var(--muted)'}}>Пропуск повторов может работать нестабильно. Если движение дёргается, отключите его.</p>
{expanded&&<button className="row" role="switch" aria-checked={displayOn} onClick={()=>{localStorage.pvDisplay=String(!displayOn);setDisplayOn(!displayOn)}}><Sun/>Яркость дисплея<small>{displayOn?'Вкл.':'Выкл.'}</small><i/></button>}
{!full&&displaySlider}{displayOn&&displayError&&<p role="alert">{displayError}</p>}
{expanded&&<div className="settings">
{choice('scale','Масштаб SR',[1.01,1.25,1.5,2].map(n=>[n,n+'×']))}
{choice('height','Обработка',[[0,'Исходное'],[720,'720p'],[900,'900p'],[1080,'1080p']])}
{choice('multiplier','Генерация',[[1,'Выкл.'],[9,'Цель 60 FPS'],...[2,3,4,5,6].map(n=>[n,n+'×'])])}
{choice('quality','Качество VFG',[[0,'Низкое'],[1,'Среднее'],[2,'Высокое']])}
{choice('nrStyle','Стиль NR',[[0,'A'],[1,'B'],[2,'C']])}
{choice('nrResolution','Разрешение NR',[480,720,900,1080,1440,2160].map(n=>[n,n+'p']))}
<label>Пик HDR, нит<input aria-label="Пиковая яркость" type="number" min="120" max="10000" placeholder="Авто" defaultValue={prefs.peak||''} onBlur={e=>{const n=Math.round(+e.target.value);const peak=n>=120&&n<=10000?n:0;set('peak',peak);e.target.value=peak||''}}/></label>
{choice('nrPasses','Проходы NR',[[1,'1'],[2,'2'],[3,'3']])}
</div>}
</section>
<footer>{cache?'Просмотр из буфера':active?[m.phase==='starting'?'Подготовка обработки…':m.message||m.phase,m.fps>0&&m.phase==='running'&&m.paused!=='yes'&&Math.round(m.fps)+' FPS',m.hdr&&'HDR'].filter(Boolean).join(' · '):'Оригинал · обработка отключена'}</footer>
</>}</aside></main></div></Panel.Provider>}
const hint=document.createElement('div')
hint.className='hint';document.body.append(hint)
let hintTimer
function clearHint(){clearTimeout(hintTimer);hint.hidden=true}
clearHint()
document.addEventListener('pointerover',e=>{
 const b=e.target.closest('[data-hint]');if(!b||b.contains(e.relatedTarget))return
 clearHint()
 hintTimer=setTimeout(()=>{
 if(!b.isConnected||!b.matches(':hover'))return
 hint.textContent=b.dataset.hint;hint.hidden=false
 const r=b.getBoundingClientRect()
 hint.style.left=Math.max(8,Math.min(innerWidth-hint.offsetWidth-8,r.left+(r.width-hint.offsetWidth)/2))+'px'
 hint.style.top=(r.top<80?r.bottom+7:r.top-hint.offsetHeight-6)+'px'
 },500)
})
document.addEventListener('pointerout',e=>{if(!e.target.closest('[data-hint]')?.contains(e.relatedTarget))clearHint()})
for(const event of ['pointerdown','keydown','blur','resize','scroll'])window.addEventListener(event,clearHint,true)
document.oncontextmenu=e=>e.preventDefault();
createRoot(document.querySelector('#root')).render(<App/>);