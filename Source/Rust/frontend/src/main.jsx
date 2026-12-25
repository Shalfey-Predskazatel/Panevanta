import React, { useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { invoke } from "@tauri-apps/api/core";
import { listen as listenEvent } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  Heart, Trash2, Activity, ArrowRight, ChartNoAxesCombined, Clock3, Expand, FileText, Film, Keyboard,
  GripHorizontal, Image as Picture, Layers3, Maximize, Minus, Monitor, Moon, Play, Radio, RefreshCw, ScanLine, Settings2, Sparkles,
  PanelTop, PictureInPicture2, Scan, Square, Sun, Volume2, VolumeX, X,
} from "lucide-react";
import { Button } from "./components/ui/button";
import { Card } from "./components/ui/card";
import { Dialog, DialogContent, DialogTrigger } from "./components/ui/dialog";
import { Select, SelectGroup, SelectItem } from "./components/ui/select";
import { Switch } from "./components/ui/switch";
import { installTooltips, reducedMotion, useGlass } from "./lib/glass";
import { observeControls, playUi } from "./lib/feedback";
import { inputRates, tuneWindow } from "./lib/tuning";
import brand from "./assets/panevanta.png";
import "@fontsource-variable/ibm-plex-sans/wght.css";
import "./styles.css";
import "./mono.css";
import "./liquid.css";

const defaults = {
  settings: { input: 0, multiplier: 4, height: 1080, quality: 1, sr: true, scale: 1.5, hdr: true, peak: 0, nr: true, nrDetail: true, nrResolution: 480, nrStyle: 0, nrPasses: 1, nrTone: 100, nrStructure: 100, nrSkin: 100, nrAutoMask: true, nrUiCorrection: true, streamer: false },
  sourceModeScreen: true,
  hotkey: "Shift+Alt+S",
  theme: "system",
  classicPalette: true,
  mainOnTop: true,
  metrics: true,
  sound: true,
  motion: true,
};
const stateLabels = { idle: "Ожидание", starting: "Подготовка", stopping: "Остановка", running: "Обработка", error: "Ошибка" };
const fps = [[0, "Авто FPS"], ...inputRates.map((n) => [n, `${n} FPS`])];
const factors = [...[2, 3, 4, 5, 6].map((n) => [n, `${n}×`]), [0, "Авто по герцовке"], [9, "До 60 FPS"]];
const qualities = [[0, "Низкое"], [1, "Среднее"], [2, "Высокое"]];
const heights = [[0, "Исходное"], [1080, "До 1080p"], [900, "До 900p"], [720, "До 720p"]];
const scales = [1.01, 1.25, 1.5, 2].map((n) => [n, `${n}×`]);
const peakModes = [["auto", "Авто"], ["manual", "Ручной ввод"]];
const nrResolutions = [[480, "480p"], [720, "720p"], [900, "900p"], [1080, "1080p"], [1440, "1440p"], [2160, "2160p · 4K"], [0, "Разрешение монитора"]];
const nrStyles = [[0, "A"], [1, "B"], [2, "C"]];
const effectSounds = {
  vfg: ["vfgOff", "vfgOn"], sr: ["srOff", "srOn"], hdr: ["hdrOff", "hdrOn"], nr: ["nrOff", "nrOn"],
  streamer: ["streamerOff", "streamerOn"], motion: ["motionOff", "motionOn"],
  metrics: ["telemetryOff", "telemetryOn"], mainOnTop: ["pinOff", "pinOn"],
  nrAutoMask: ["nrMaskOff", "nrMaskOn"], nrUiCorrection: ["nrUiOff", "nrUiOn"],
  nrDetail: ["nrDetailOff", "nrDetailOn"],
};

const settingSounds = {
  input: "inputRate", height: "processingResolution", multiplier: "frameMultiplier",
  quality: "generationQuality", scale: "superResolutionScale", peak: "hdrPeak",
  nrResolution: "nrResolution", nrPasses: "nrPasses",
};
const nrStyleSounds = ["nrStyleA", "nrStyleB", "nrStyleC"];

function settingSound(name, value) {
  if (name === "nrStyle") return nrStyleSounds[value] ?? "select";
  return effectSounds[name]?.[Number(Boolean(value))]
    ?? settingSounds[name]
    ?? (typeof value === "boolean" ? (value ? "effectOn" : "effectOff") : "select");
}
const nrPasses = [[1, "1"], [2, "2"], [3, "3"]];
const themes = [["system", "Как в Windows"], ["dark", "Тёмная"], ["light", "Светлая"]];
const desktop = "__TAURI_INTERNALS__" in window;
const appWindow = desktop ? getCurrentWindow() : null;
// Tauri's default listener target is Any, even when Rust uses emit_to.
// A hidden tray/compact must never turn off polling in another WebView.
function listen(name, handler) {
  return listenEvent(name, handler, { target: appWindow.label });
}
const windowsTheme = window.matchMedia("(prefers-color-scheme: dark)");
const decimal = new Intl.NumberFormat("ru-RU", { maximumFractionDigits: 1 });
const version = __PANE_VERSION__;
const initialStatus = { phase: "idle", message: "Выберите источник." };

function displayNumber(value) { return Number.isFinite(value) ? decimal.format(value) : "—"; }
function sourceKey(source) { return `${source.id.screen ? "screen" : "window"}:${source.id.handle}`; }
function formatHotkey(hotkey) { return hotkey.replace(/Key(?=[A-Z])/g, "").replace(/Digit(?=\d)/g, "").split("+"); }

function useMedia(query) {
  const [value, setValue] = useState(query.matches);
  useEffect(() => {
    const change = (event) => setValue(event.matches);
    query.addEventListener("change", change);
    return () => query.removeEventListener("change", change);
  }, [query]);
  return value;
}

function useCaptureStatus(enabled, setNotice, summaryOnly = false) {
  const [status, setStatus] = useState(initialStatus);
  useEffect(() => {
    if (!enabled) return;
    let alive = true;
    let querying = false;
    let visible = false;
    let visibilityRevision = 0;
    let panelEvent = false;
    let unlisten;
    let timer;
    let phase = "idle";
    let failed = false;
    let overlaySeen = false;
    let waitingSince = 0;
    let notified = false;
    function followOutput(value) {
      if (summaryOnly || value.phase !== "running" || value.streamer || value.bypassed) {
        overlaySeen = false;
        waitingSince = 0;
        notified = false;
      } else if (value.overlay) {
        if (notified) playUi("overlayShown");
        overlaySeen = true;
        waitingSince = 0;
        notified = false;
      } else if (overlaySeen && !notified) {
        waitingSince ||= performance.now();
        if (performance.now() - waitingSince > 650) {
          playUi("overlayHidden");
          notified = true;
        }
      }
    }
    async function refresh() {
      clearTimeout(timer);
      if (!alive || !visible || document.hidden || querying) return;
      querying = true;
      const revision = visibilityRevision;
      try {
        const value = await invoke(summaryOnly ? "status_summary" : "status");
        if (!alive || !visible || document.hidden || revision !== visibilityRevision) return;
        phase = value.phase;
        followOutput(value);
        if (alive) {
          const previousError = failed;
          if (previousError) setNotice((message) => message === previousError ? "" : message);
          setStatus((previous) => {
            const keys = Object.keys(value);
            return keys.length === Object.keys(previous).length && keys.every((key) => previous[key] === value[key])
              ? previous : value;
          });
        }
        failed = false;
      } catch (error) {
        if (!alive || revision !== visibilityRevision || !visible || document.hidden) return;
        failed = String(error);
        if (alive) setNotice(failed);
      } finally {
        querying = false;
        if (alive && visible && !document.hidden) {
          const idle = phase === "idle" || phase === "error";
          timer = setTimeout(refresh, revision !== visibilityRevision ? 0 : idle ? 800 : summaryOnly ? 400 : 250);
        }
      }
    }
    async function observeVisibility() {
      try {
        const unsubscribe = await listen("panevanta-panel-visibility", ({ payload }) => {
          panelEvent = true;
          visibilityRevision += 1;
          visible = payload;
          if (!visible) followOutput(initialStatus);
          refresh();
        });
        if (!alive) {
          unsubscribe();
          return;
        }
        unlisten = unsubscribe;
        const initial = await invoke("panel_visible");
        if (!alive || panelEvent) return;
        visible = initial;
      } catch {
        if (!alive || panelEvent) return;
        visible = true;
      }
      refresh();
    }
    const visibilityChanged = () => { visibilityRevision += 1; refresh(); };
    document.addEventListener("visibilitychange", visibilityChanged);
    const completed = listen("panevanta-finished", visibilityChanged);
    observeVisibility();
    return () => {
      alive = false;
      clearTimeout(timer);
      unlisten?.();
      completed.then((dispose) => dispose()).catch(() => {});
      document.removeEventListener("visibilitychange", visibilityChanged);
    };
  }, [enabled, setNotice, summaryOnly]);
  return [status, setStatus];
}

function useControlFeedback(sound, motion, owner = true) {
  useEffect(() => {
    if (owner) return observeControls({ sound, motion });
  }, [sound, motion, owner]);
}

function IconButton({ label, icon: Icon, ...props }) {
  return <Button size="icon" type="button" data-tooltip={label} aria-label={label} {...props}><Icon size={17} strokeWidth={1.75} aria-hidden="true" /></Button>;
}

function HdrPeakField({ value, onChange, disabled, active, automaticPeak, report }) {
  const [draft, setDraft] = useState(String(value || automaticPeak || 500));
  const [invalid, setInvalid] = useState(false);
  const editing = useRef(false);
  const lastManual = useRef(value || null);
  useEffect(() => {
    if (value > 0) {
      lastManual.current = value;
      setDraft(String(value));
    }
    setInvalid(false);
  }, [value, disabled]);
  useEffect(() => releaseInput, []);

  function releaseInput() {
    if (!editing.current) return;
    editing.current = false;
    invoke("peak_input", { editing: false }).catch(() => {});
  }

  async function focusInput(event) {
    if (!active || !desktop || (event.type !== "focus" && event.button !== 0) || editing.current) return;
    if (event.type === "pointerdown") event.preventDefault();
    const input = event.currentTarget;
    editing.current = true;
    try {
      await invoke("peak_input", { editing: true });
      if (!editing.current || !input.isConnected || input.disabled) return releaseInput();
      input.focus({ preventScroll: true });
      input.select();
    } catch (error) {
      releaseInput();
      report(error);
    }
  }

  function commit(event) {
    const input = event.currentTarget;
    releaseInput();
    if (!input.checkValidity()) {
      playUi("inputReject");
      setInvalid(true);
      setDraft(String(value));
      return;
    }
    const next = input.valueAsNumber;
    setInvalid(false);
    if (next !== value) onChange(next);
  }

  return <>
    <Field id="peak-mode" label="Пиковая яркость" options={peakModes}
      value={value === 0 ? "auto" : "manual"} disabled={disabled}
      onChange={(mode) => onChange(mode === "auto" ? 0 : (lastManual.current || automaticPeak || 500), mode === "auto" ? "hdrAuto" : "hdrManual")} />
    {value > 0 && <label className="pv-field">
      <span>Пиковая яркость, нит</span>
      <input className="pv-select" type="number" id="peak-nits" min="120" max="10000" step="1" required
        inputMode="numeric" value={draft} disabled={disabled} onChange={(event) => { setInvalid(false); setDraft(event.target.value); }}
        onPointerDown={focusInput} onClick={focusInput}
        onFocus={(event) => { playUi("inputFocus"); focusInput(event); }} onBlur={commit} onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.preventDefault();
            flushSync(() => setDraft(String(value)));
            event.currentTarget.blur();
          } else if (event.key === "Enter") event.currentTarget.blur();
        }} />
      {invalid && <small role="alert">Введите целое число от 120 до 10 000 нит.</small>}
    </label>}
  </>;
}

function BrandMark({ size }) {
  return <img className="pv-app-mark" src={brand} alt="" width={size} height={size} draggable="false" style={{flex:"none",pointerEvents:"none"}} />;
}

function Field({ id, label, value, onChange, options, disabled = false }) {
  return (
    <div className="pv-field">
      <label htmlFor={id}>{label}</label>
      <Select id={id} value={value} onValueChange={onChange} disabled={disabled}>
        {options.map(([key, caption]) => <SelectItem key={key} value={key}>{caption}</SelectItem>)}
      </Select>
    </div>
  );
}

const nrStyleMotion = [
  { transform: "translateX(-1px) scale(.985,.95)" },
  { transform: "scale(.99,.91)" },
  { transform: "translateX(1px) scale(.985,.95)" },
];
const nrLevelMotion = {
  "nr-tone": { transform: "translateY(-2px)", opacity: .72 },
  "nr-structure": { transform: "scaleX(1.13)" },
  "nr-skin": { transform: "scale(1.09)", opacity: .78 },
};

function NrStyle({ value, onChange, disabled }) {
  return (
    <fieldset className="pv-nr-style" disabled={disabled}>
      <legend>Стиль NR</legend>
      <div>{nrStyles.map(([key, label]) => (
        <label key={key}>
          <input data-action-motion={["style-a", "style-b", "style-c"][key]} type="radio" name="nr-style" value={key} checked={value === key} onChange={(event) => {
            animateFeedback(event.currentTarget.nextElementSibling, nrStyleMotion[key], 155);
            onChange(key);
          }} />
          <span><b>{label}</b></span>
        </label>
      ))}</div>
    </fieldset>
  );
}

function NrLevel({ id, label, value, onCommit, disabled }) {
  const [draft, setDraft] = useState(null);
  const readout = useRef(null);
  const level = draft ?? value;
  function commit(event) {
    const next = event.currentTarget.valueAsNumber;
    setDraft(null);
    if (next !== value) {
      animateFeedback(readout.current, nrLevelMotion[id] || nrLevelMotion["nr-tone"], 150);
      onCommit(next);
    }
  }
  return (
    <div className="pv-nr-level">
      <label htmlFor={id}>{label}</label>
      <input id={id} type="range" min="0" max="100" step="1" value={level} disabled={disabled}
        style={{ "--nr-level": `${level}%` }}
        onChange={(event) => setDraft(event.currentTarget.valueAsNumber)}
        onPointerUp={commit} onPointerCancel={() => setDraft(null)}
        onKeyUp={commit} onBlur={commit} />
      <output ref={readout} htmlFor={id}>{level}%</output>
    </div>
  );
}

function Effect({ effect, icon: Icon, title, description, enabled, onToggle, disabled, children }) {
  return (
    <section className="pv-effect" data-enabled={enabled}>
      <div className="pv-effect-head">
        <span className="pv-icon-frame"><Icon size={20} strokeWidth={1.65} aria-hidden="true" /></span>
        <div className="min-w-0 flex-1"><h3>{title}</h3><p>{description}</p></div>
        <Switch data-effect-motion={effect} aria-label={title} checked={enabled} onCheckedChange={onToggle} disabled={disabled} />
      </div>
      <div className="pv-effect-fields">{children}</div>
    </section>
  );
}

function Metric({ label, value, unit, icon: Icon }) {
  return (
    <div className="pv-metric">
      <dt><Icon size={15} strokeWidth={1.7} aria-hidden="true" />{label}</dt>
      <dd>{value}{value !== "—" && <small>{unit}</small>}</dd>
    </div>
  );
}

function waitingForSource(status) {
  return status.waitingForSource || (status.phase === "running" && !status.streamer && !status.bypassed && status.overlay === false);
}

function statusLabel(status) {
  if (status.waitingForHdr) return "Ожидание HDR";
  if (waitingForSource(status)) return "Ожидание окна";
  if (status.bypassed) return "Без эффектов";
  return stateLabels[status.phase] || stateLabels.idle;
}

function StatusChip({ status }) {
  return <span className="pv-status-chip" data-phase={status.waitingForHdr || waitingForSource(status) ? "waiting" : status.bypassed ? "idle" : status.phase}><span aria-hidden="true" />{statusLabel(status)}</span>;
}

function usePalette(prefs, dark, embedded=false) {
  React.useLayoutEffect(() => {
    if (embedded) return;
    const root = document.documentElement;
    root.dataset.palette = (prefs.classicPalette ?? defaults.classicPalette) ? "classic" : "mono";
    root.dataset.theme = dark ? "dark" : "light";
    root.dataset.effects = prefs.motion ? "on" : "off";
  }, [dark, prefs.motion, prefs.classicPalette, embedded]);
}

function InterfaceSettings({ prefs, ready, onPalette, onTheme, onMotion, onSound, onTop, onOpenChange }) {
  return (
    <Dialog onOpenChange={onOpenChange}>
      <DialogTrigger asChild><IconButton icon={Settings2} label="Настройки интерфейса" data-action-motion="settings" disabled={!ready} /></DialogTrigger>
      <DialogContent title="Настройки интерфейса" description="Оформление и отклик элементов RTX Screen Enhancer.">
        <Field id="theme" label="Цветовая тема" options={themes} value={prefs.theme} onChange={onTheme} />
        <div className="pv-pref-row pv-palette-row">
          <span className="pv-palette-sample" aria-hidden="true"><Layers3 size={19}/></span>
          <div><b>Классическая палитра</b><small>{(prefs.classicPalette ?? defaults.classicPalette)?"Фиолетовые оттенки":"Монохромное стекло"}</small></div>
          <Switch data-action-motion="palette" aria-label="Классическая палитра" checked={(prefs.classicPalette ?? defaults.classicPalette)} onCheckedChange={onPalette} disabled={!ready}/>
        </div>
        <div className="pv-pref-row">
          <div><b>Звуки действий</b><small>Выбор, старт, остановка и ошибки.</small></div>
          <Switch data-action-motion="pref-sound" aria-label="Звуки действий" checked={prefs.sound} onCheckedChange={onSound} />
        </div>
        <div className="pv-pref-row">
          <div><b>Визуальные эффекты</b><small>Стекло, подсветка курсора и анимации.</small></div>
          <Switch data-action-motion="pref-motion" aria-label="Визуальные эффекты" checked={prefs.motion} onCheckedChange={onMotion} />
        </div>
        <div className="pv-pref-row">
          <div><b>Основное окно поверх остальных</b><small>Компактная панель всегда поверх окон.</small></div>
          <Switch data-action-motion="pin" aria-label="Основное окно поверх остальных" checked={prefs.mainOnTop} onCheckedChange={onTop} />
        </div>
      </DialogContent>
    </Dialog>
  );
}

const tuningEffects = [["vfg", "Генерация кадров"], ["sr", "RTX SR"], ["hdr", "RTX HDR"], ["nr", "DLSS 5"]];
const targets = [24, 30, 48, 60, 72, 90, 100, 120, 144, 165, 180, 240].map((value) => [value, `${value} FPS`]);

const QueueProgress=React.memo(function QueueProgress({rows,job,index,count,paused}){
  const short=path=>path?.split(/[\\/]/).pop();
  return <div className="running-list">
          <strong>Очередь · {count||rows.length} файлов</strong>
          {(rows.length?rows.map(r=>r.source.path):[job?.input,...(job?.queue||[]).map(r=>r.input)]).map((path,i)=>{
            const n=i+1+(rows.length?0:job?.completed||0);
            return <div key={n} aria-current={n===(index||1)?"step":undefined}><span>{n} · {short(path)}</span><small>{n<(index||1)?"Пройден":n===(index||1)?paused?"Пауза":"В работе":"Ожидает"}</small></div>
          })}
        </div>;
});
function timeLabel(seconds){
 if(!Number.isFinite(seconds)||seconds<0)return 'уточняется'
 const s=Math.max(1,Math.round(seconds))
 if(s<60)return s+' с'
 if(s<3600)return Math.floor(s/60)+' мин '+s%60+' с'
 return Math.floor(s/3600)+' ч '+Math.floor(s%3600/60)+' мин'
}
function readPrefs(key){try{return JSON.parse(localStorage.getItem(key)||'null')}catch{return null}}
function savePrefs(key,data){try{localStorage.setItem(key,JSON.stringify(data))}catch{}}
// Output FPS measured on a 1920x1080 24 fps animation sample. AV1 balanced, normal path.
const referenceGPU='NVIDIA GeForce RTX 5060 Laptop GPU'
const referenceFPS={'1440/120/1':[241,149,41],'1080/120/0':[null,199,44],'2160/120/1':[null,104,36],'1440/60/1':[null,135,48],'1440/120/0':[null,151,42]}
function exportCost({source:{info:i},opt:o,fx:f},gpu){
 const height=o.height||Math.min(i.width,i.height),rate=o.fps||i.rate||1
 const q=Number(f.quality??1),vfg=o.fps>0,srcRate=Math.round(i.rate)
 const key=JSON.stringify([gpu,i.codec,i.width,i.height,srcRate,!!i.hdr,height,o.format,o.quality,o.fps,!!f.sr,!!f.hdr,vfg?q:null,!!o.fast,!!o.skipRepeats,!!f.nr,f.nr?f.nrResolution:null,f.nr?f.nrPasses:null,f.nr?f.nrStyle:null])
 const measured=readPrefs('pv.gpu.rates3')?.[key]
 const sr=+!!f.sr,ratio=Math.max(.15,(height/1440)**2)
 const reference=referenceFPS[[height,rate,sr].join('/')]?.[q]
 const matches=gpu===referenceGPU&&i.width===1920&&i.height===1080&&srcRate===24&&vfg&&!o.fast&&o.format==='av1'&&o.quality===1&&!f.hdr&&!f.nr&&!i.hdr&&reference
 const encode=({av1:1,hevc:.94,h264:.84}[o.format]||1)*([.88,1,1.28][o.quality]||1)
 const approx=(vfg?(reference||[241,149,41][q]/ratio**[.62,.5,.26][q]):240/ratio**.73)/(encode*(1+.38*!!f.hdr+(f.nr?1.4*(f.nrPasses||1)*Math.max(.5,(f.nrResolution||720)/720):0)))
 const speed=measured||matches||approx
 const frames=i.photo?0:Math.round((i.duration||0)*rate)
 return {key,frames,rate,seconds:i.photo?3:4+frames/speed,measured,reference:!!matches,speed}
}
function saveRate(key,speed){
 const h=readPrefs('pv.gpu.rates3')||{}
 delete h[key];h[key]=speed
 savePrefs('pv.gpu.rates3',Object.fromEntries(Object.entries(h).slice(-400)))
}

function ExportStudio({ settings, nrAvailable, active, ready }) {
  const [open,setOpen]=useState(false);
  const [source,setSource]=useState(null);
  const [folder,setFolder]=useState("");
  const [opt,setOpt]=useState({format:"hevc",container:"mkv",fps:0,height:0,quality:1});
  const [fx,setFx]=useState({...settings,nr:false,hdr:false,sr:true,peak:1000});
  const [state,setState]=useState({});
  const [pending,setPending]=useState(false);
  const [canceling,setCanceling]=useState(false);
  const [confirmCancel,askCancel]=useState(false)
  const historyMark=useRef(0)
  const estimateRef=useRef([])
  const [error,setError]=useState("");
  const [preset,setPreset]=useState("custom");
  const photo=source?.info.photo;
  const [rows,setRows]=useState([]);
  const [unified,setUnified]=useState(true)
  const [cleanup,setCleanup]=useState(null)
  const [gpu,setGpu]=useState(''),[profile,selectGPU]=useState(''),[measuring,setMeasuring]=useState(false),[version,revision]=useState(0)
  const machine=profile||gpu
  useEffect(()=>{if(open&&!gpu)invoke('export_adapter').then(g=>setGpu(g||'Текущий ПК')).catch(()=>setGpu('Текущий ПК'))},[open])
  const cards=[...new Set([gpu,referenceGPU,...(readPrefs('pv.cards')||[])].filter(Boolean))]
  async function measure(){
    const item=snapshot()[index]
    setMeasuring(true)
    try{await task(async()=>{
      const result=await invoke('export_measure',{job:{...item.opt,input:item.source.path,folder:item.folder,settings:item.fx}})
      if(!(result?.fps>0))throw Error('Замер не завершён')
      saveRate(exportCost(item,gpu).key,result.fps)
      savePrefs('pv.cards',cards);selectGPU('');revision(v=>v+1)
    })}finally{setMeasuring(false)}
  }
  const learned=useRef(new Map())
  async function clearFiles(remove=false){
    setPending(true)
    try{
      const previous=['video','photo'].map(k=>readPrefs('pv.lastExport.'+k)?.folder).filter(p=>typeof p==='string'&&p)
      const info=await invoke("export_cleanup",{previous,remove})
      setCleanup({...info,done:remove})
    }catch(e){setCleanup({error:String(e)})}finally{setPending(false)}
  }
  const [index,at]=useState(0);
  const [library,setLibrary]=useState(()=>{
    try{return JSON.parse(window.localStorage.getItem("panevanta.presets.v1"))||{items:[],defaults:{}}}catch{return {items:[],defaults:{}}}
  });
  const [title,nameTemplate]=useState("");
  const kind=photo?"photo":"video";
  useEffect(()=>{if(!source||!open)return;savePrefs('pv.lastExport.'+kind,{opt,fx,folder:source.folder===folder?null:folder})},[source,open,opt,fx,folder,kind])
  const savedTemplates=library.items.filter(x=>x.kind===kind);
  function saveLibrary(value){
    try{window.localStorage.setItem("panevanta.presets.v1",JSON.stringify(value));setLibrary(value);return true}
    catch{setError("Не удалось сохранить шаблоны");return false}
  }
  function saveTemplate(){
    const name=title.trim();
    if(!name)return;
    const id=kind+"-"+name;
    const item={id,name,kind,opt,fx};
    if(saveLibrary({...library,items:[...library.items.filter(t=>t.id!==id),item]})){
      setPreset(id);nameTemplate("");playUi("settingsApplied")
    }
  }
  function adapt(src,template){
    const pic=src.info.photo;
    const fx={...settings,nr:settings.nr&&nrAvailable,hdr:false,sr:true,peak:settings.peak||1000,...template?.fx,streamer:false};
    if(!nrAvailable)fx.nr=false;
    if(src.info.hdr)fx.hdr=false;
    const opt={format:pic?"png":"hevc",fps:0,height:0,container:"mkv",quality:1,fast:false,skipRepeats:false,...template?.opt};
    if(pic||opt.fps<src.info.rate)opt.fps=0;
    return {source:src,folder:src.folder,opt,fx,preset:template?.id||"custom"}
  }
  function snapshot(){
    return rows.map((row,i)=>{
      if(i===index)return {source,folder,opt,fx,preset}
      if(!unified||row.source.info.photo!==photo)return row
      return {...adapt(row.source,{opt,fx,id:preset}),folder:folder===source.folder?row.source.folder:folder}
    })
  }
  function edit(list,i){
    const r=list[i];setRows(list);at(i);setSource(r.source);setFolder(r.folder);setOpt(r.opt);setFx(r.fx);setPreset(r.preset);nameTemplate("");
  }
  function copyGroup(){
    const list=snapshot().map(r=>r.source.info.photo!==photo?r:{...adapt(r.source,{opt,fx,id:preset}),folder:folder===source.folder?r.source.folder:folder});
    edit(list,index);playUi("settingsApplied");
  }
  const busy=Boolean(state.busy);
  const paused=Boolean(state.paused);
  const [closing,setClosing]=useState(false);
  const [operation,setOperation]=useState("");
  const restored=useRef(false);
  useEffect(()=>{
    if(!ready||!desktop)return;
    let live=true;
    const sub=listen("export-close-request",()=>{if(live){setOpen(true);setClosing(true);}});
    return ()=>{live=false;sub.then(off=>off()).catch(()=>{});};
  },[ready]);
  async function control(save,quit=false){
    return task(async()=>{
      setOperation(save?"Сохраняем паузу…":"Останавливаем экспорт…");
      try {
        let current=await invoke("export_status");
        if(current.busy){
          if(save)await invoke("export_pause");
          else {await invoke("export_cancel");setCanceling(true);}
          do{
            await new Promise(resolve=>setTimeout(resolve,300));
            current=await invoke("export_status");
            setState(current);
          }while(current.busy);
        }
        running.current=false;
        if(save&&!current.paused&&!current.status?.path)throw Error(current.status?.error||"Не удалось сохранить паузу");
        if(!save&&current.paused){
          await invoke("export_discard");
          setState({});setOpen(false);
        }
        if(quit)await invoke("export_exit");
      }finally{setClosing(false);setOperation("");setCanceling(false);}
    });
  }
  const resume=()=>task(async()=>{
    const prev=readPrefs('pv.queue.eta')
    if(Array.isArray(prev?.list)&&prev.list.length===status.count&&prev.list[status.index-1]?.key&&(!state.job?.input||prev.list[status.index-1].input===state.job.input))estimateRef.current=prev.list
    await invoke("export_resume");
    running.current=true;
    setState({...state,busy:true,paused:false,status:{...status,error:null,stage:"Восстановление позиции"}});
    playUi("start");
  });
  const locked=pending||busy||paused;
  const status=state.status||{};
  const showQueue=(busy||paused)&&(rows.length>1||state.job?.queue?.length||status.count>1);
  useEffect(()=>{if(!busy&&!paused||!open)askCancel(false)},[busy,paused,open])
  const estimates=React.useMemo(()=>busy||paused?estimateRef.current:source?snapshot().map(r=>exportCost(r,machine)):[],[busy,paused,rows,source,opt,fx,index,unified,machine,version])
  const ordinal=(status.index||1)-1, cur=estimates[ordinal]
  const tail=estimates.slice(ordinal+1).reduce((t,e)=>{
    const speed=cur?.key===e.key&&status.frames>=40&&status.speed>0?status.speed:learned.current.get(e.key)
    return t+(speed&&e.frames?4+e.frames/speed:e.seconds)
  },0)
  const fileRemain=status.speed>0&&status.total>0?Math.max(0,status.total-status.frames)/status.speed:null
  const remain=fileRemain==null?null:fileRemain+tail
  useEffect(()=>{
    if(!busy||!cur||!(status.speed>0)||status.frames<80||status.stage!=='Обработка'||Date.now()-historyMark.current<2200)return
    learned.current.set(cur.key,status.speed)
    historyMark.current=Date.now()
    if(status.frames>=Math.min(600,cur.frames*.6))saveRate(cur.key,status.speed)
  },[status,busy,cur])
  const percent=status.total?Math.min(busy?99:100,Math.floor(1000*status.frames/status.total)/10):0;
  const running=useRef(false);
  const body=useRef(null);
  const [pollError,setPollError]=useState(false);
  const [unseen,setUnseen]=useState(false);
  useEffect(()=>{
    if(!ready||pending||(!open&&!busy&&restored.current))return;
    restored.current=true;
    let alive=true;
    let timer;
    async function poll(){
      try{
        const next=await invoke("export_status");
        if(!alive||!next)return;
        setPollError(false);
        if(!next.busy){
          setCanceling(false);
          if(running.current && !open)setUnseen(true);
          if(running.current)playUi(next.status?.path?"ready":next.status?.error?.includes("отменён")?"cancelStart":"error");
        }
        running.current=next.busy;
        setState(prev=>!next.paused&&!prev.busy&&!next.busy&&source&&!prev.status?prev:next.busy&&prev.job?{...next,job:prev.job}:next);
        if(next.busy)timer=setTimeout(poll,400);
      }catch{
        if(alive){setPollError(true);timer=setTimeout(poll,1200);}
      }
    }
    poll();
    return ()=>{alive=false;clearTimeout(timer);};
  },[open,busy,ready,pending]);
  async function task(fn){
    setPending(true);setError("");
    try{await fn();}catch(e){playUi("error");setError(String(e));setOpen(true);}finally{setPending(false);}
  }
  useEffect(()=>{
    if(!ready||!desktop)return;
    const drop=listen("panevanta-export-files",({payload})=>{
      if(locked)return;
      if(payload.length)select(false,payload.length===1?payload[0]:payload);
    });
    return ()=>{drop.then(off=>off()).catch(()=>{});};
  },[ready,locked,settings,nrAvailable,library]);
  function select(folderOnly,dropped=null){
    task(async()=>{
      const next=await invoke("export_pick",{folder:folderOnly,dropped});
      if(!next)return;
      playUi("select");
      if(folderOnly){setFolder(next.path);return;}
      if(body.current)body.current.scrollTop=0;
      const list=(next.items||[next]).map(src=>{
        const primary=library.defaults[src.info.photo?"photo":"video"];
        const chosen=library.items.find(t=>t.id===primary)
        const previous=chosen?null:readPrefs('pv.lastExport.'+(src.info.photo?'photo':'video'))
        const entry=adapt(src,chosen||previous)
        if(previous?.folder)entry.folder=previous.folder
        return entry
      });
      setUnified(true);edit(list,0);setState({});setUnseen(false);setOpen(true);
      if(next.errors?.length)setError("Пропущены файлы · "+next.errors.join(" · "));
    });
  }
  function applyPreset(value){
    playUi("settingsApplied");
    setPreset(value);
    if(value==="custom")return;
    const template=savedTemplates.find(t=>t.id===value);
    if(template){const config=adapt(source,template);setFx(config.fx);setOpt(config.opt);return}
    const full=value==="master";
    const hdr=value==="hdr";
    const film=value==="smooth";
    const small=value==="small";
    setOpt({format:photo?(hdr?"avif":small?"jpg":"png"):(full?"av1":small?"h264":"hevc"),
      container:small?"mp4":"mkv",quality:full||hdr?2:small?0:1,height:full?2160:small?720:film?1080:0,
      fps:film?60:0,skipRepeats:!!opt.skipRepeats});
    setFx({...fx,nr:full&&nrAvailable,hdr,sr:!small,quality:film?2:1,nrResolution:full?1080:720,nrPasses:1,nrStyle:0});
  }
  function change(key,value,effect=false){
    playUi(settingSound(key,value));
    setPreset("custom");
    if(effect){
      setFx(prev=>({...prev,[key]:value}));
      if(key==="hdr"&&value)setOpt(prev=>({...prev,format:photo?"avif":prev.format==="h264"?"hevc":prev.format}));
    }else setOpt(prev=>({...prev,[key]:value}));
  }
  function field(key,label,options,effect=false,disabled=false){
    const value=(effect?fx:opt)[key];
    return <Field id={(effect?"export-fx-":"export-")+key} label={label} options={options} value={value}
      disabled={locked||disabled} onChange={v=>change(key,typeof value==="number"?Number(v):v,effect)} />;
  }
  function toggle(key,label,disabled=false){
    return <div className="exp-toggle"><span>{label}</span><Switch data-action-motion={"export-"+key} aria-label={label} checked={fx[key]} onCheckedChange={v=>change(key,v,true)} disabled={locked||disabled}/></div>;
  }
  const formats=photo?(fx.hdr?[["avif","AVIF · HDR"]]:[["png","PNG"],["jpg","JPEG"],["webp","WebP"],["tiff","TIFF"],["avif","AVIF"],["bmp","BMP"]]):
    [["hevc","HEVC · H.265"],["av1","AV1"],...fx.hdr?[]:[["h264","H.264"]]];
  const start=()=>task(async()=>{
    const [first,...queue]=snapshot().map(r=>({...r.opt,input:r.source.path,folder:r.folder,settings:r.fx}));
    const local=snapshot().map(r=>exportCost(r,gpu))
    selectGPU('');estimateRef.current=local;learned.current.clear();historyMark.current=0;
    savePrefs('pv.queue.eta',{list:local.map((e,i)=>({...e,input:i?queue[i-1].input:first.input}))});askCancel(false);
    await invoke("export_start",{job:{...first,queue}});
    running.current=true;
    playUi("start");
    setState({busy:true,status:{stage:"Открытие файла"}});
  });
  const short=path=>path?.split(/[\\/]/).pop();
  function changeExportOpen(next){
    if(!next){if(operation)return;setClosing(false);setOpen(false);playUi("settingsClose");return;}
    if(paused){setOpen(true);return;}
    if(locked){if(busy)setOpen(true);return;}
    select(false);
  }
  return <Dialog open={open} onOpenChange={changeExportOpen}>
    <DialogTrigger asChild><Button type="button" className="exp-trigger" data-action-motion="export" disabled={!ready||pending}><Film size={17}/>{paused?"Продолжить экспорт · "+percent+"%":busy?"Экспорт · "+(status.total?String(percent).replace(".",",")+"%":status.stage||"Подготовка"):"Экспорт фото и видео"}<ArrowRight size={16}/></Button></DialogTrigger>
    {!busy&&!open&&<Button type="button" className="exp-trigger" disabled={pending} data-action-motion="export-show" onClick={()=>clearFiles()}><Trash2 size={16}/>Очистить временные файлы экспорта</Button>}
    {cleanup&&!open&&!busy&&<div className="exp-decision" role="alertdialog" style={{display:'grid',gap:10,overflowWrap:'anywhere',padding:14,lineHeight:1.45}}>
      <b>{cleanup.error||(cleanup.done?'Очистка завершена':cleanup.count?'Удалить временные файлы?':'Остатков экспорта нет')}</b>
      {!!cleanup.count&&<div>Объектов {cleanup.count} · Папок {cleanup.locations} · {(cleanup.bytes/1048576).toFixed(1)} МБ</div>}
      {!!cleanup.skipped&&<small>Недоступных папок {cleanup.skipped}</small>}
      <small>Исходники, готовые файлы и сохранённая пауза останутся на месте.</small>
      <div className="exp-controls"><Button disabled={pending} onClick={()=>setCleanup(null)}>Закрыть</Button>
      {!!cleanup.count&&!cleanup.done&&<Button disabled={pending} variant="danger" onClick={()=>clearFiles(true)}>Удалить</Button>}</div>
    </div>}
    {unseen&&!open&&!busy&&<Button className="exp-trigger" data-action-motion="export-show" disabled={pending}
      onClick={()=>{setUnseen(false);setOpen(true);playUi("settings");}}>
      {status.path?"Экспорт завершён":"Результат экспорта"}<ArrowRight size={16}/>
    </Button>}
    {closing?<DialogContent mode="export" title="Закрыть RTX Screen Enhancer?" description="Экспорт ещё идёт. Что сделать с готовой частью?">
        <div className="exp-decide">
          {operation?<p role="status">{operation}</p>:<>
          <Button disabled={pending} onClick={()=>control(true,true)}>Сохранить паузу и выйти</Button>
          <Button variant="danger" disabled={pending} onClick={()=>control(false,true)}>Остановить, удалить временные файлы и выйти</Button>
          <Button disabled={pending} onClick={()=>setClosing(false)}>Остаться в программе</Button></>}
        </div>
      </DialogContent>:<DialogContent mode="export" title="Экспорт фото и видео" description="Выберите параметры обработки и сохранения. Исходный файл останется без изменений.">
      <div className={"exp-body"+(source?" exp-loaded":"")} ref={body}>
        {showQueue?<QueueProgress rows={rows} job={rows.length?undefined:state.job} index={status.index} count={status.count} paused={paused}/>:!source&&state.job?<p className="exp-name">{short(state.job.input)} · {state.job.format.toUpperCase()} · {state.job.fps?state.job.fps+" FPS":"Исходная частота"}</p>:<Button className="exp-source" data-action-motion="export-source" disabled={locked} onClick={()=>select(false)}>
          {photo?<Picture size={22}/>:<Film size={22}/>}
          <span>{source?short(source.path):"Выбрать фото или видео"}{source&&<small>{source.info.width} × {source.info.height} · {source.info.codec.toUpperCase()}{!photo&&" · "+Number(source.info.rate.toFixed(2))+" FPS"}</small>}</span><ArrowRight size={18}/>
        </Button>}
        {source&&!showQueue&&<>
          {rows.length>1&&<div className="batch-bar">
            <div className="exp-toggle" style={{flexBasis:'100%'}}><span>{photo?'Общие настройки для всех фото':'Общие настройки для всех видео'}</span><Switch aria-label="Общие настройки" checked={unified} disabled={locked} onCheckedChange={v=>{if(!v)setRows(snapshot());setUnified(v)}}/></div>
            <Field id="export-queue" label={"Очередь · "+rows.length} value={String(index)} disabled={locked}
              options={rows.map((r,i)=>[String(i),(i+1)+". "+short(r.source.path)])}
              onChange={v=>edit(snapshot(),+v)}/>
            {!unified&&<Button data-action-motion="export-show" disabled={locked} onClick={copyGroup}>{photo?"Ко всем фото":"Ко всем видео"}</Button>}
            <Button data-action-motion="export-cancel" variant="danger" disabled={locked} onClick={()=>edit(snapshot().filter((_,i)=>i!==index),Math.max(0,index-1))}>Убрать</Button>
          </div>}
          <div className="batch-bar templates">
            <input data-action-motion="export-preset" aria-label="Имя шаблона" disabled={locked} placeholder="Имя шаблона" value={title} maxLength={46} onChange={e=>nameTemplate(e.target.value)}/>
            <Button data-action-motion="export-show" disabled={locked||!title.trim()} onClick={saveTemplate}>{savedTemplates.some(t=>t.name===title.trim())?"Обновить":"Сохранить шаблон"}</Button>
            {savedTemplates.some(t=>t.id===preset)&&<>
              <Button data-action-motion="export-show" aria-pressed={library.defaults[kind]===preset} disabled={locked} onClick={()=>saveLibrary({...library,defaults:{...library.defaults,[kind]:library.defaults[kind]===preset?null:preset}})}>{library.defaults[kind]===preset?"✓ По умолчанию":"Сделать основным"}</Button>
              <Button data-action-motion="export-cancel" disabled={locked} onClick={()=>{if(saveLibrary({items:library.items.filter(t=>t.id!==preset),defaults:{...library.defaults,[kind]:library.defaults[kind]===preset?null:library.defaults[kind]}}))setPreset("custom")}}>Удалить шаблон</Button>
            </>}
          </div>
          <div className="exp-fields">
            <Field id="export-preset"  label="Пресет" value={preset} disabled={locked} onChange={applyPreset}
              options={[[ "custom","Свои настройки"],...savedTemplates.map(t=>[t.id,(library.defaults[kind]===t.id?"★ ":"")+t.name]),["small","Компактный · 720p"],...!photo&&source.info.rate<=60?[["smooth","Плавность · 60 FPS"]]:[],["master","Детали · 4K"],...source.info.hdr?[]:[["hdr","Кино · HDR"]]]} />
            {field("height","Разрешение",[[0,"Исходное"],[480,"480p"],[720,"HD · 720p"],[1080,"Full HD · 1080p"],[1440,"QHD · 1440p"],[2160,"4K · 2160p"],[4320,"8K · 4320p"]])}
            {field("format",photo?"Формат":"Кодек NVIDIA",formats)}
            {!photo&&field("container","Контейнер",[["mkv","MKV"],["mp4","MP4"]])}
            {field("quality","Качество файла",[[0,"Экономное"],[1,"Баланс"],[2,"Максимум"]],false,["png","bmp","tiff"].includes(opt.format))}
          </div>
          {!photo&&opt.fast&&opt.fps>0&&<small>Быстрый режим · промежуточная обработка до {(opt.height||source.info.height)>1440?1440:(opt.height||source.info.height)>1080?1080:900}p. Готовый файл сохраняет выбранное разрешение. Возможна потеря деталей.</small>}
          {!photo&&<small>{opt.container==="mkv"?"MKV сохраняет звуковые дорожки и субтитры.":"MP4 · звук AAC, без субтитров."}</small>}
          <section className="exp-section">
            <h3><Layers3 size={17}/> Эффекты RTX</h3>
            <div className="exp-fields exp-effects">
              {!photo&&<div className="exp-toggle"><span>Быстрый VFG</span><Switch aria-label="Быстрый VFG" data-action-motion="export-fps" checked={!!opt.fast} disabled={locked||!opt.fps||(opt.height||source.info.height)<=900} onCheckedChange={v=>change("fast",v)}/></div>}
              {toggle("sr","RTX SR")}{toggle("hdr","RTX HDR",source.info.hdr)}
              {fx.hdr&&field("peak","Пик HDR",Array.from(new Set([400,500,600,1000,1500,2000,fx.peak])).sort((a,b)=>a-b).map(v=>[v,v+" нит"]),true)}
              {!photo&&field("fps","Генерация VFG",[[0,"Без генерации"],...[30,48,50,60,90,120].filter(v=>v>=source.info.rate).map(v=>[v,v+" FPS"])])}
              {!photo&&field("quality","Качество VFG",qualities,true,!opt.fps)}
              {!photo&&<div style={{gridColumn:'1 / -1'}}><div className="exp-toggle"><span>Пропуск повторов</span><Switch data-action-motion="export-fps" aria-label="Пропуск повторов" aria-describedby="skip-warning" checked={!!opt.skipRepeats} disabled={locked} onCheckedChange={v=>change('skipRepeats',v)}/></div><small id="skip-warning" style={{display:'block',marginTop:6,lineHeight:1.4}}>Пропуск повторов может работать нестабильно. Если движение дёргается, отключите его.</small></div>}
            </div>
          </section>
          <section className="exp-section">
            {toggle("nr","DLSS 5 · Neural Rendering",!nrAvailable)}
            {!nrAvailable&&<small>Библиотека DLSS NR недоступна</small>}
            {fx.nr&&<div className="exp-nr">
              <div className="exp-fields">
                {field("nrStyle","Стиль NR",nrStyles,true)}
                {field("nrResolution","Разрешение NR",[...nrResolutions.slice(0,-1),[0,"По кадру"]],true)}
                {field("nrPasses","Проходы NR",nrPasses,true)}
                {toggle("nrDetail","Лица и текстуры")}
                {toggle("nrAutoMask","Автомаска")}{toggle("nrUiCorrection","Коррекция интерфейса")}
              </div>
              {[["nrTone","Локальный тон"],["nrStructure","Структура"],["nrSkin","Кожа"]].map(([key,label])=><NrLevel key={key} id={"file-"+key} value={fx[key]} label={label} onCommit={v=>change(key,v,true)} disabled={locked||key!=="nrTone"&&!fx.nrDetail}/>)}
            </div>}
          </section>
          <Button className="exp-folder" data-action-motion="export-folder" disabled={locked} onClick={()=>select(true)}><span>Папка · {folder}</span><ArrowRight size={16}/></Button>
        </>}
        {source?.info.hdr&&<p>Исходный HDR будет преобразован в SDR до обработки.</p>}
        {active&&<p>Остановите обработку экрана перед экспортом.</p>}
        {source&&!photo&&!busy&&!paused&&<section className="gpu-time">
          <Field id="estimate-gpu" label="Видеокарта для прогноза" options={cards.map(g=>[g,g])} value={machine} disabled={locked||!gpu} onChange={selectGPU}/>
          <Button type="button" data-action-motion="export-measure" disabled={locked||active||!gpu} onClick={measure}>{measuring?'Идёт пробный рендер…':'Замерить на этом ПК'}</Button>
          <small>{measuring?'Обрабатываю фрагмент выбранного видео. Образец удалится автоматически.':'Замер использует текущие параметры и до 8 секунд выбранного ролика. Выбор карты меняет только прогноз.'}</small>
        </section>}
      </div>
      {(busy||paused||source||error||status.error||status.path||pollError)&&<div className="exp-footer">
        {!busy&&!paused&&source&&!status.path&&estimates.length>0&&<div className="time-preview"><b>Примерно {timeLabel(estimates.reduce((n,e)=>n+e.seconds,0))}{estimates.length>1?' на всю очередь':''}</b>{!photo&&<small>{estimates.every(e=>e.measured)?'Замер · '+machine:estimates.every(e=>e.measured||e.reference)?'По замерам · '+machine:'Ориентир · '+referenceGPU+' · уточните замером'}{estimates[index]&&' · '+Math.round(estimates[index].speed)+' кадр/с'}</small>}</div>}
        {pollError&&<p role="status">Повторное подключение…</p>}
        {(error||status.error)&&<p role="alert">{error||status.error}</p>}
        {(busy||paused)&&<div role="status">{status.count>1&&status.file&&<div className="exp-name">{status.index} / {status.count} · {status.file}</div>}<div className="render-line"><span>{operation||status.stage} · {status.frames||0} кадров{status.total?' · '+(percent===0&&status.frames?'<0,1':String(percent).replace('.',','))+'%':''}</span>{status.speed>0&&<span>{status.speed} кадр/с{cur&&cur.rate>1?' · '+(status.speed/cur.rate).toFixed(2).replace('.',',')+'×':''}</span>}</div>{busy&&remain!=null&&<div className="render-line eta-live"><span>{status.count>1?'Файл':'Осталось'} ≈ {timeLabel(fileRemain)}</span>{status.count>1&&estimates.length===status.count&&<strong>Вся очередь ≈ {timeLabel(remain)}</strong>}</div>}<progress aria-label="Ход экспорта" max="100" value={status.total?percent:undefined}/></div>}
        {status.path&&!busy&&<Button className="exp-folder" data-action-motion="export-show" onClick={()=>task(()=>invoke("export_reveal"))}><span>{status.count>1?"Готово · "+status.count+" файлов · Показать последний":"Показать в папке · "+short(status.path)}</span><ArrowRight size={16}/></Button>}
        {(busy||paused)&&confirmCancel?<div className="exp-decision" role="alertdialog" aria-label="Подтвердить отмену"><b>{paused?'Удалить сохранённый прогресс?':'Прервать экспорт? Прогресс текущего файла будет потерян.'}</b><div className="exp-controls"><Button autoFocus disabled={pending} data-action-motion="export-show" onClick={()=>askCancel(false)}>Назад</Button><Button variant="danger" data-action-motion="export-cancel" disabled={pending} onClick={()=>{askCancel(false);control(false)}}>{paused?'Удалить':'Да, прервать'}</Button></div></div>:busy||paused?<div className="exp-controls">
          {paused?<Button disabled={pending||active} data-action-motion="export-run" onClick={resume}><Play size={16}/>Продолжить</Button>:(!photo||rows.length>1)&&<Button data-action-motion="export-run" disabled={pending||canceling||status.stage==="Сохранение и проверка"} onClick={()=>control(true)}>Пауза</Button>}
          <Button data-action-motion="export-cancel" variant="danger" disabled={pending||canceling} onClick={()=>askCancel(true)}>{canceling?"Отмена…":paused?"Удалить паузу":"Отменить экспорт"}</Button>
        </div>:
          source&&<Button data-action-motion="export-run" variant="default" size="launch" disabled={locked||active} onClick={start}><Play size={17}/>{rows.length>1?"Начать экспорт · "+rows.length:"Начать экспорт"}</Button>}
      </div>}
    </DialogContent>}
  </Dialog>;
}

function TuneDialog({ ready, source, settings, nrAvailable, beforeStart, onApply, play }) {
  const [open, setOpen] = useState(false);
  const [effects, setEffects] = useState({});
  const [goal, setGoal] = useState(120);
  const [working, setWorking] = useState(false);
  const [saving, setSaving] = useState(false);
  const [step, setStep] = useState("");
  const [result, setResult] = useState(null);
  const [error, setError] = useState("");
  const cancellation = useRef(null);
  const device = useRef(null);
  const original = useRef(null);
  useEffect(() => () => cancellation.current?.abort(), []);
  useEffect(() => {
    if (!open || saving) return;
    if (!source || sourceKey(source) !== sourceKey({ id: device.current })
        || Object.keys(settings).some((key) => settings[key] !== original.current?.[key])) {
      cancellation.current?.abort();
      setOpen(false);
      setResult(null);
    }
  }, [open, saving, settings, source]);
  useEffect(() => {
    if (!open || !desktop) return;
    let alive = true;
    const cancel = listen("panevanta-cancel-tuning", () => { if (alive) cancelTuning(); });
    const hidden = listen("panevanta-panel-visibility", ({ payload }) => {
      if (alive && !payload) {
        cancellation.current?.abort();
        setResult(null);
        setOpen(false);
      }
    });
    return () => {
      alive = false;
      for (const sub of [cancel, hidden]) sub.then((dispose) => dispose()).catch(() => {});
    };
  }, [open]);

  function cancelTuning() {
    const controller = cancellation.current;
    if (controller && !controller.signal.aborted) {
      play("tuneCancel");
      controller.abort();
    }
  }

  function changeOpen(next) {
    if (saving || (next && (!ready || !source))) return;
    if (!next && cancellation.current) {
      cancelTuning();
      return;
    }
    if (next) {
      play("tuneOpen");
      device.current = source.id;
      original.current = settings;
      setStep("");
      setEffects({ vfg: settings.multiplier !== 1, sr: settings.sr, hdr: settings.hdr, nr: settings.nr && nrAvailable });
      setResult(null);
      setError("");
    }
    if (!next) play("tuneClose");
    setOpen(next);
  }

  async function start() {
    if (cancellation.current || saving || !ready) return;
    play(result ? "tuneRetry" : "tuneStart");
    const task = new AbortController();
    cancellation.current = task;
    setWorking(true);
    setError("");
    setResult(null);
    setStep("Проверяю выбранное окно…");
    try {
      await beforeStart();
      const next = await tuneWindow({
        invoke: (cmd, args) => invoke(cmd, cmd === "begin_tuning" ? { ...args, before: original.current } : args),
        source: device.current, settings, goal, effects, nrAvailable, signal: task.signal,
        progress: (label, index) => setStep(`Замер ${index} · ${label}`),
      });
      setResult(next);
      play(next.reached ? "tuneResult" : "tuneFallback");
    } catch (reason) {
      if (task.signal.aborted) {
        setStep("Автоподбор отменён.");
      } else {
        play("error");
        setError(reason instanceof Error ? reason.message : String(reason));
      }
    } finally {
      cancellation.current = null;
      setWorking(false);
    }
  }

  const best = result?.best;
  async function apply() {
    if (!best || saving || working) return;
    setSaving(true);
    setError("");
    try {
      await onApply(device.current, original.current, best.settings);
      setOpen(false);
      play("settingsApplied");
    } catch (reason) {
      play("error");
      setError(String(reason));
    } finally {
      setSaving(false);
    }
  }
  return (
    <Dialog open={open} onOpenChange={changeOpen}>
      <DialogTrigger asChild>
        <Button data-action-motion="tune" variant="glass" type="button" disabled={!ready || !source || source.id.screen} className="pv-tune-button">
          <ScanLine size={16} /> Автоподбор
        </Button>
      </DialogTrigger>
      <DialogContent mode="tune" title="Автоподбор настроек" description="Запустите видео или игру в выбранном окне. Во время замеров держите источник открытым и оставьте сцену в движении.">
        <div className="pv-tune-controls">
          <Field id="tune-goal" label="Целевой вывод" options={targets} value={goal}
            onChange={(value) => { play("tuneGoal"); setGoal(Number(value)); setResult(null); }} disabled={working || saving} />
          <div className="pv-tune-effects">
            {tuningEffects.map(([key, name]) => <label key={key}>
              <input data-action-motion={"tune-" + key} type="checkbox" checked={Boolean(effects[key])} disabled={working || saving || (key === "nr" && !nrAvailable)}
                onChange={(event) => { play(settingSound(key, event.target.checked)); setEffects({ ...effects, [key]: event.target.checked }); setResult(null); }} />
              {name}
            </label>)}
          </div>
          <div className="pv-tune-status" data-tune-state={working ? "running" : error ? "error" : result ? "done" : undefined} aria-live="polite">
            {working && <p>{step}</p>}
            {!!error && <p data-error>{error}</p>}
            {!!result && !best && <p data-error>{result.results.find((trial) => trial.error)?.error || "Замер не дал устойчивых кадров."}</p>}
            {best && <>
              <h3>{result.reached ? "Цель достигнута" : "Цель на тесте не достигнута"}</h3>
              <p>{best.label} · <b>{displayNumber(best.fps)} FPS</b> · минимум {displayNumber(best.low)} FPS · {displayNumber(best.delay)} мс</p>
              <p>{best.settings.height ? `До ${best.settings.height}p` : "Исходное разрешение"}{best.settings.multiplier > 1 ? ` · VFG ${best.settings.multiplier}×` : ""}{best.settings.nr ? ` · NR ${best.settings.nrResolution ? `${best.settings.nrResolution}p` : "дисплей"}` : ""}</p>
              {best.hz > 0 && best.hz < goal && <p>Частота дисплея в этом сеансе — {displayNumber(best.hz)} Гц.</p>}
              {!result.reached && <p>Если замеру мешала фоновая нагрузка, закройте лишние приложения, переключите профиль питания на производительный и повторите тест.</p>}
              <details onToggle={(event) => play(event.currentTarget.open ? "tuneDetails" : "tuneFold")}>
                <summary data-action-motion="tune-details">Все замеры</summary>
                <ul>{result.results.map((trial, index) => <li key={index}>{trial.label} · {trial.error || `${displayNumber(trial.fps)} FPS · ${displayNumber(trial.delay)} мс`}</li>)}</ul>
              </details>
            </>}
            {!working && !result && !error && step === "Автоподбор отменён." && <p>{step}</p>}
          </div>
          <div className="pv-tune-actions">
            {working
              ? <Button data-action-motion="tune-cancel" variant="glass" type="button" onClick={cancelTuning}>Отменить</Button>
              : <Button data-action-motion={result ? "tune-retry" : "tune-start"} variant="glass" type="button" disabled={!ready || saving || !Object.values(effects).some(Boolean)} onClick={start}>{result ? "Повторить" : "Начать замер"}</Button>}
            {!!best && !working && <Button data-action-motion="tune-apply" type="button" disabled={!ready || saving} onClick={apply}>
              {result.reached ? "Применить" : "Применить лучший замер"}
            </Button>}
          </div>
        </div>
      </DialogContent>
    </Dialog>
  );
}

function App({ compactStatus, onEmbeddedPrefs, initialPrefs = defaults, initialNrAvailable = false }) {
  const embedded = Boolean(compactStatus);
  const [prefs, setPrefs] = useState(initialPrefs);
  const prefsRef = useRef(initialPrefs);
  const lastFactor = useRef(initialPrefs.lastMultiplier ?? 4);
  const saveQueue = useRef(Promise.resolve());
  const prefsRevision = useRef(0);
  const mounted = useRef(true);
  const pendingSaves = useRef(0);
  const sourceRefresh = useRef(0);
  const sourceRevision = useRef(-1);
  const [sources, setSources] = useState([]);
  const [loadingSources, setLoadingSources] = useState(false);
  const [loadedNrAvailable, setNrAvailable] = useState(initialNrAvailable);
  const nrAvailable = embedded ? initialNrAvailable : loadedNrAvailable;
  const [selected, setSelected] = useState("");
  const [notice, setNotice] = useState("");
  const [reopened, setReopened] = useState(false);
  const [mainStatus, setMainStatus] = useCaptureStatus(desktop && !embedded, setNotice);
  const status = compactStatus || mainStatus;
  const [ready, setReady] = useState(!desktop || embedded);
  const [pending, setPending] = useState(false);
  const [editingHotkey, setEditingHotkey] = useState(false);
  const writingHotkey = useRef(false);
  const systemDark = useMedia(windowsTheme);
  const dark = prefs.theme === "dark" || (prefs.theme === "system" && systemDark);
  const reduced = useMedia(reducedMotion);
  const effects = prefs.motion && !reduced;
  const active = status.phase === "starting" || status.phase === "running";
  const busy = status.phase === "stopping" || pending;
  const dragRegion = active || busy ? undefined : "";
  const { settings } = prefs;
  const nrDisabled = !ready || !nrAvailable || !settings.nr;
  const availableSources = settings.streamer ? sources.filter((item) => !item.id.screen) : sources;
  const selection = availableSources.find((item) => sourceKey(item) === selected);

  useGlass(effects && !embedded);
  useControlFeedback(ready && prefs.sound, effects, !embedded);
  useEffect(() => {
    if (desktop && ready && !embedded) invoke("sync_panel_focus").catch(() => {});
  }, [status.phase, ready, embedded]);

  useEffect(() => {
    if (desktop && ready && !embedded) invoke("panel_ready").catch(() => {});
  }, [ready, embedded]);

  usePalette(prefs,dark,embedded);
  useEffect(()=>{
    if (desktop && ready && !embedded) invoke("palette_icon",{dark,classic:(prefs.classicPalette ?? defaults.classicPalette)}).catch(report);
  },[ready,embedded,dark,prefs.classicPalette]);

  function play(cue) {
    if (desktop && prefsRef.current.sound) invoke("feedback", { cue }).catch(() => {});
  }

  function report(error, audible = true) {
    setNotice(String(error));
    if (audible) play("error");
  }

  async function refreshSources(streamer = prefsRef.current.settings.streamer) {
    if (!desktop) return;
    const generation = ++sourceRefresh.current;
    setLoadingSources(true);
    try {
      const [next, current] = await invoke("sources", { streamer });
      if (sourceRefresh.current !== generation || prefsRef.current.settings.streamer !== streamer) return;
      if (current.revision < sourceRevision.current) return;
      sourceRevision.current = current.revision;
      setSources(next);
      setSelected(current.id ? sourceKey(current) : "");
    } catch (error) {
      if (sourceRefresh.current === generation) throw error;
    } finally {
      if (sourceRefresh.current === generation) setLoadingSources(false);
    }
  }

  useEffect(() => {
    if (!desktop) return;
    let alive = true;
    mounted.current = true;
    let preferenceEvent = false;
    const settingsListener = listen("panevanta-preferences", ({ payload }) => {
      if (!alive) return;
      preferenceEvent = true;
      const revision = ++prefsRevision.current;
      if (pendingSaves.current) {
        // A tray edit can be interleaved with one or more optimistic edits.
        // Fetch the merged values after all of our in-flight writes settle.
        saveQueue.current.then(async () => {
          if (!alive || revision !== prefsRevision.current) return;
          const current = await invoke("preferences");
          if (!alive || revision !== prefsRevision.current) return;
          const refresh = prefsRef.current.settings.streamer !== current.settings.streamer;
          applyPrefs(current);
          if (refresh) await refreshSources(current.settings.streamer);
        }).catch((error) => { if (alive) report(error, false); });
        return;
      }
      const streamerChanged = prefsRef.current.settings.streamer !== payload.settings.streamer;
      prefsRef.current = payload;
      lastFactor.current = payload.lastMultiplier;
      setPrefs(payload);
      if (streamerChanged) refreshSources(payload.settings.streamer).catch((error) => report(error, false));
    });
    const sourceListener = listen("panevanta-source", ({ payload }) => {
      if (!alive || payload.revision <= sourceRevision.current) return;
      sourceRevision.current = payload.revision;
      setSelected(payload.id ? sourceKey(payload) : "");
      refreshSources().catch((error) => { if (alive) report(error, false); });
    });
    const unlisten = !embedded && listen("panevanta-error", ({ payload }) => { if (alive) report(payload, false); });
    if (!embedded) invoke("nr_available").then((available) => { if (alive) setNrAvailable(available); }).catch(() => {});
    Promise.all([settingsListener, sourceListener, unlisten]).then(() =>
      embedded ? prefsRef.current : invoke("preferences")
    ).then((value) => {
      if (!alive) return;
      if (!preferenceEvent && !prefsRevision.current) applyPrefs(value);
      setReady(true);
      refreshSources().catch((error) => { if (alive) report(error, false); });
    }).catch((error) => { if (alive) report(error, false); }).finally(() => { if (alive) setReady(true); });
    let reopenTimer;
    const reopenListener = !embedded && listen("panevanta-reopened", () => {
      if (!alive) return;
      setReopened(true);
      clearTimeout(reopenTimer);
      reopenTimer = setTimeout(() => setReopened(false), 3500);
    });
    return () => {
      alive = false;
      mounted.current = false;
      prefsRevision.current += 1;
      clearTimeout(reopenTimer);
      if (reopenListener) reopenListener.then((stop) => stop()).catch(() => {});
      sourceRefresh.current += 1;
      if (unlisten) unlisten.then((stop) => stop()).catch(() => {});
      sourceListener.then((stop) => stop()).catch(() => {});
      settingsListener.then((stop) => stop()).catch(() => {});
    };
  }, []);

  function applyPrefs(next) {
    if (!mounted.current) return;
    prefsRef.current = next;
    lastFactor.current = next.lastMultiplier;
    setPrefs(next);
    onEmbeddedPrefs?.(next);
  }

  function savePreferences(command, args, cue) {
    if (!desktop) return;
    const revision = ++prefsRevision.current;
    pendingSaves.current += 1;
    saveQueue.current = saveQueue.current.then(async () => {
      try {
        const [accepted, warning] = await invoke(command, args);
        if (!mounted.current) return;
        if (revision === prefsRevision.current) applyPrefs(accepted);
        if (cue) play(cue);
        if (warning) report(warning, false);
      } catch (error) {
        if (!mounted.current) return;
        if (revision === prefsRevision.current) {
          try {
            const accepted = await invoke("preferences");
            if (revision === prefsRevision.current) applyPrefs(accepted);
          } catch {
            // Keep the original command error visible if the refresh also fails.
          }
        }
        report(error);
      } finally {
        pendingSaves.current -= 1;
      }
    });
  }

  function changePrefs(patch, cue) {
    applyPrefs({ ...prefsRef.current, ...patch });
    setNotice("");
    savePreferences("update_preferences", patch, cue);
  }

  function setting(name, value, cue = settingSound(name, value)) {
    if (name === "multiplier" && value !== 1) lastFactor.current = value;
    applyPrefs({ ...prefsRef.current, lastMultiplier: lastFactor.current, settings: { ...prefsRef.current.settings, [name]: value } });
    setNotice("");
    savePreferences("update_quick", { edit: { field: name, value } }, cue);
  }

  async function streamerMode(streamer) {
    setting("streamer", streamer);
    await saveQueue.current;
    if (prefsRef.current.settings.streamer !== streamer) return;
    await refreshSources(streamer);
  }

  function selectSource(value) {
    const target = availableSources.find((item) => sourceKey(item) === value);
    if (!target) return;
    play("select");
    setNotice("");
    setSelected(value);
    if (!settings.streamer) prefsRef.current = { ...prefsRef.current, sourceModeScreen: target.id.screen };
    saveQueue.current = saveQueue.current.then(async () => {
      try {
        const [current, warning] = await invoke("select_source", { source: target.id, streamer: settings.streamer });
        sourceRevision.current = Math.max(sourceRevision.current, current.revision);
        if (warning) report(warning, false);
      } catch (error) {
        report(error);
        await refreshSources().catch(() => {});
      }
    });
  }

  async function toggle() {
    if (!desktop || busy || (!active && !selection)) return;
    setPending(true);
    setNotice("");
    try {
      await saveQueue.current;
      if (active) {
        await invoke("stop");
      } else {
        await invoke("toggle", { startOnly: true, expected: selection.id });
      }
      if (!embedded) setMainStatus(await invoke("status"));
    } catch (error) { report(error); }
    finally { setPending(false); }
  }

  async function captureHotkey(event) {
    if (!editingHotkey) return;
    if (event.key === "Tab") return;
    event.preventDefault();
    if (event.key === "Escape") { play("hotkeyCancel"); setEditingHotkey(false); return; }
    if (event.repeat || writingHotkey.current) return;
    const mods = [event.shiftKey && "Shift", event.ctrlKey && "Ctrl", event.altKey && "Alt", event.metaKey && "Super"].filter(Boolean);
    if (!mods.length || !event.code || /^(Shift|Control|Alt|Meta)(Left|Right)$/.test(event.code)) return;
    const hotkey = [...mods, event.code].join("+");
    writingHotkey.current = true;
    try {
      const warning = desktop ? await invoke("change_hotkey", { hotkey }) : null;
      prefsRef.current = { ...prefsRef.current, hotkey };
      setPrefs(prefsRef.current);
      onEmbeddedPrefs?.(prefsRef.current);
      setNotice(warning || "");
      setEditingHotkey(false);
      play("hotkeySaved");
    } catch (error) { report(error); }
    finally { writingHotkey.current = false; }
  }

  const windowAction = (method, cue) => async () => {
    if (!appWindow) return;
    try {
      const restoring = method === "toggleMaximize" && await appWindow.isMaximized().catch(() => false);
      play(restoring ? "restore" : cue);
      await appWindow[method]();
    } catch (error) { report(error); }
  };
  const currentInput = (active && status.input) || settings.input;
  const currentFactor = (active && status.factor) || settings.multiplier;
  const target60 = currentFactor === 9;
  const output = target60 ? 60 : currentInput && currentFactor ? currentInput * currentFactor : null;
  const hasPresentFps = prefs.metrics && active && Number.isFinite(status.presentFps);
  const progress = output && hasPresentFps ? Math.min(100, Math.max(0, Math.round(status.presentFps / output * 100))) : 0;
  const hotkey = formatHotkey(prefs.hotkey);
  const vfg = settings.multiplier !== 1;

  return (
    <div className="pv-app" data-embedded={embedded || undefined}>
      <header className="pv-titlebar" data-tauri-drag-region={embedded ? undefined : dragRegion} data-glass>
        <div className="pv-brand" data-tauri-drag-region={dragRegion}>
          <BrandMark size={43} />
          <div data-tauri-drag-region={dragRegion}><strong>RTX Screen</strong><small>ENHANCER</small></div>
        </div>
        <div className="pv-title-actions">
          {!embedded && <Button type="button" variant="glass" className="pv-boosty" data-action-motion="boosty" aria-label="Поддержать Shalfey-Predskazatel на Boosty" data-tooltip="Поддержать Shalfey-Predskazatel на Boosty" onClick={() => invoke("open_boosty").catch(report)}><Heart size={16} strokeWidth={2} fill="currentColor" aria-hidden="true"/><span>Boosty</span></Button>}
          <IconButton data-action-motion="sound" icon={prefs.sound ? Volume2 : VolumeX} label={prefs.sound ? "Выключить звуки" : "Включить звуки"} aria-pressed={prefs.sound} onClick={() => changePrefs({ sound: !prefs.sound })} disabled={!ready} />
          <IconButton data-action-motion="motion" icon={Sparkles} label={prefs.motion ? "Выключить визуальные эффекты" : "Включить визуальные эффекты"} aria-pressed={prefs.motion} onClick={() => changePrefs({ motion: !prefs.motion }, settingSound("motion", !prefs.motion))} disabled={!ready} />
          <IconButton data-action-motion="theme-cycle" icon={dark ? Sun : Moon} label={dark ? "Включить светлую тему" : "Включить тёмную тему"} onClick={() => changePrefs({ theme: dark ? "light" : "dark" }, dark ? "themeLight" : "themeDark")} disabled={!ready} />
          <InterfaceSettings prefs={prefs} ready={ready} onPalette={(classicPalette)=>changePrefs({classicPalette},"theme")} onOpenChange={(open) => play(open ? "settings" : "settingsClose")} onTheme={(theme) => changePrefs({ theme }, theme === "system" ? "theme" : theme === "dark" ? "themeDark" : "themeLight")} onMotion={(motion) => changePrefs({ motion }, settingSound("motion", motion))} onSound={(sound) => changePrefs({ sound })} onTop={(mainOnTop) => changePrefs({ mainOnTop }, settingSound("mainOnTop", mainOnTop))} />
          {!embedded && <StatusChip status={status} />}
          <div className="pv-window-controls">
            {!embedded && desktop && <IconButton data-action-motion="mini" icon={PictureInPicture2} label="Открыть мини-панель" disabled={!ready}
              onClick={() => invoke("show_compact_panel").catch(report)} />}
            <IconButton data-action-motion="minimize" icon={Minus} label="Свернуть" onClick={windowAction("minimize", "minimize")} />
            <IconButton data-action-motion="maximize" icon={Maximize} label="Развернуть или восстановить" onClick={windowAction("toggleMaximize", "maximize")} />
            <IconButton data-action-motion="to-tray" icon={X} label="Свернуть RTX Screen Enhancer в трей" variant="danger" onClick={windowAction("close", "tray")} />
          </div>
        </div>
      </header>

      {reopened && <div className="pv-reopen-notice" data-animate={prefs.motion} role="status">
        <BrandMark size={30} />
        <span>RTX Screen Enhancer уже запущен</span>
      </div>}
      <main className="pv-main">
        <h1 className="sr-only">Панель управления RTX Screen Enhancer</h1>
        <div className="pv-layout">
          <div className="pv-stack">
            <Card aria-labelledby="source-title" className="pv-source-card">
              <div className="pv-section-head">
                <div className="pv-heading"><Monitor size={20} aria-hidden="true" /><h2 id="source-title">Источник видео</h2></div>
                <div className="pv-source-actions">
                  <TuneDialog ready={desktop && ready && !active && !busy && !loadingSources} source={selection} settings={settings} nrAvailable={nrAvailable} play={play}
                    beforeStart={() => saveQueue.current}
                    onApply={async (source, before, trial) => {
                      await saveQueue.current;
                      const accepted = await invoke("apply_tuning", { source, before, trial });
                      applyPrefs(accepted);
                      setNotice("");
                    }} />
                  <IconButton data-action-motion="refresh" icon={RefreshCw} label="Обновить список источников" className="pv-refresh-button" data-refreshing={loadingSources || undefined}
                    disabled={active || busy || loadingSources || !desktop} onClick={() => { play("refresh"); setNotice(""); refreshSources().catch(report); }} />
                </div>
              </div>
              <div className="pv-stream-mode" data-enabled={settings.streamer}>
                <span className="pv-stream-icon"><Radio size={17} aria-hidden="true" /></span>
                <div><strong>Режим стримера</strong><small>Отдельное окно для захвата в OBS</small></div>
                <Switch data-action-motion="streamer" aria-label="Режим стримера" checked={settings.streamer} disabled={!ready || active || busy || loadingSources}
                  onCheckedChange={(value) => streamerMode(value).catch(report)} />
              </div>
              <label className="sr-only" htmlFor="source">Источник захвата</label>
              <Select id="source" value={selection ? selected : ""} placeholder={loadingSources ? "Поиск источников…" : availableSources.length ? "Выберите источник" : "Нет доступных источников"}
                onValueChange={selectSource} disabled={active || busy || loadingSources || !availableSources.length}>
                {[[true, "Экраны"], [false, "Окна"]].map(([screen, label]) => {
                  const group = availableSources.filter((item) => item.id.screen === screen);
                  return group.length > 0 && <SelectGroup key={label} label={label}>{group.map((item) => <SelectItem key={sourceKey(item)} value={sourceKey(item)}>{item.label}</SelectItem>)}</SelectGroup>;
                })}
              </Select>
              <div className="pv-source-fields">
                <Field id="input" label="Входная частота" options={fps} value={settings.multiplier === 9 ? 0 : settings.input} onChange={(v) => setting("input", Number(v))} disabled={!ready || settings.multiplier === 9} />
                <Field id="height" label="Разрешение обработки" options={heights} value={settings.height} onChange={(v) => setting("height", Number(v))} disabled={!ready} />
              </div>
            </Card>

            <Card aria-labelledby="effects-title" className="pv-effects">
              <div className="pv-section-head"><div className="pv-heading"><Layers3 size={20} aria-hidden="true" /><h2 id="effects-title">Эффекты RTX</h2></div></div>
              <Effect effect="vfg" icon={Film} title="Генерация кадров" description="Video Frame Generation" enabled={vfg}
                disabled={!ready} onToggle={(on) => setting("multiplier", on ? lastFactor.current : 1, settingSound("vfg", on))}>
                <Field id="multiplier" label="Множитель" options={factors} value={vfg ? settings.multiplier : lastFactor.current} onChange={(v) => setting("multiplier", Number(v))} disabled={!ready || !vfg} />
                <div className="exp-toggle"><span>Быстрый VFG · ниже детализация</span><Switch data-action-motion="quality" aria-label="Быстрый VFG для экрана" checked={!!settings.fastVfg} onCheckedChange={v=>setting("fastVfg",v,"settingsApplied")} disabled={!ready||!vfg}/></div>
                <Field id="quality" label="Качество генерации" options={qualities} value={settings.quality} onChange={(v) => setting("quality", Number(v))} disabled={!ready || !vfg} />
              </Effect>
              <Effect effect="sr" icon={Expand} title="Суперразрешение" description="Video Super Resolution" enabled={settings.sr}
                disabled={!ready} onToggle={(value) => setting("sr", value)}>
                <Field id="scale" label="Масштаб" options={scales} value={settings.scale} onChange={(v) => setting("scale", Number(v))} disabled={!ready || !settings.sr} />
              </Effect>
              <Effect effect="hdr" icon={Layers3} title="Расширение диапазона" description="RTX Video HDR" enabled={settings.hdr}
                disabled={!ready} onToggle={(value) => setting("hdr", value)}>
                <HdrPeakField value={settings.peak} onChange={(value, cue) => setting("peak", value, cue)} disabled={!ready || !settings.hdr || busy}
                  active={active} automaticPeak={status.rtxHdrActive ? status.hdrPeakNits : null} report={report} />
                {status.phase === "running" && <p className="pv-hdr-peak" role="status">
                  {status.rtxHdrActive && status.hdrOutput && status.hdrPeakNits > 0
                    ? `RTX HDR активен · лимит ${displayNumber(status.hdrPeakNits)} нит`
                    : settings.hdr ? "RTX HDR ещё не активен." : status.hdrOutput ? "Исходный HDR · RTX HDR выключен." : "RTX HDR выключен."}
                </p>}
              </Effect>
              <Effect effect="nr" icon={Sparkles} title="DLSS 5 Neural Rendering" description={nrAvailable ? "Освещение и материалы" : "Требуется NVIDIA runtime DLSS 5 NR"}
                enabled={settings.nr && nrAvailable} disabled={!ready || !nrAvailable}
                onToggle={(value) => setting("nr", value)}>
                <NrStyle value={settings.nrStyle} onChange={(value) => setting("nrStyle", value)} disabled={nrDisabled} />
                <Field id="nr-resolution" label="Разрешение NR" options={nrResolutions} value={settings.nrResolution}
                  onChange={(v) => setting("nrResolution", Number(v))} disabled={nrDisabled} />
                <Field id="nr-passes" label="Проходы NR" options={nrPasses} value={settings.nrPasses}
                  onChange={(v) => setting("nrPasses", Number(v))} disabled={nrDisabled} />
                <NrLevel id="nr-tone" label="Локальный тон NR" value={settings.nrTone}
                  onCommit={(v) => setting("nrTone", v, "nrTone")} disabled={nrDisabled} />
                <NrLevel id="nr-structure" label="Структура NR" value={settings.nrStructure}
                  onCommit={(v) => setting("nrStructure", v, "nrStructure")} disabled={nrDisabled || !settings.nrDetail} />
                <NrLevel id="nr-skin" label="Кожа NR" value={settings.nrSkin}
                  onCommit={(v) => setting("nrSkin", v, "nrSkin")} disabled={nrDisabled || !settings.nrDetail} />
                <label className="pv-nr-details">
                  <input data-action-motion="nr-mask" type="checkbox" checked={settings.nrAutoMask} disabled={nrDisabled || !settings.nrDetail}
                    onChange={(event) => setting("nrAutoMask", event.target.checked)} />
                  Автоматическая маска
                </label>
                <label className="pv-nr-details">
                  <input data-action-motion="nr-ui" type="checkbox" checked={settings.nrUiCorrection} disabled={nrDisabled}
                    onChange={(event) => setting("nrUiCorrection", event.target.checked)} />
                  Коррекция элементов интерфейса
                </label>
                <label className="pv-nr-details">
                  <input data-action-motion="nr-detail" type="checkbox" checked={settings.nrDetail} disabled={nrDisabled}
                    onChange={(event) => setting("nrDetail", event.target.checked)} />
                  Улучшать лица и текстуры тела
                </label>
                {(status.nrLoading || status.nrError) && <p className="pv-nr-status" role="status">
                  {status.nrError || "DLSS 5 готовит модель. Обработка видео продолжается."}
                </p>}
              </Effect>
            </Card>
          </div>

          <aside className="pv-stack" aria-label="Управление и диагностика">
            <Card className="pv-session" aria-labelledby="session-title">
              <div className="pv-session-hero" data-glass data-phase={status.phase}>
                <span className="pv-glass-tiles" aria-hidden="true"><i/><i/></span>
                <div className="pv-session-header">
                  <h2 id="session-title">Текущий сеанс</h2>
                  {!embedded && <div className="pv-session-phase"><StatusChip status={status} /></div>}
                </div>
                <div className="pv-target">
                  <div className="pv-target-ring" style={{ "--fps-progress": `${progress}%` }}>
                    <strong>{output || (settings.multiplier > 1 ? `${settings.multiplier}×` : settings.multiplier === 0 ? "Авто" : "—")}</strong>
                    {output && <small>FPS</small>}
                  </div>
                  <div className="pv-target-detail">
                    <span>{output ? "Цель вывода" : vfg ? "Генерация кадров" : "Генерация кадров выключена"}</span>
                    {target60 ? <small>По смене кадров</small> : output > 0 && <small>{currentInput} FPS <ArrowRight aria-hidden="true" size={13} /> {currentFactor}×</small>}
                    {hasPresentFps && <small>{displayNumber(status.presentFps)} FPS сейчас</small>}
                  </div>
                </div>
                <p className="pv-current-source" data-tooltip={selection?.label}><Monitor size={14} aria-hidden="true" /><span>{selection?.label || "Источник не выбран"}</span></p>
                {active && currentFactor > 1 && <p className="pv-cadence">Новых кадров · {displayNumber(status.captureFps)} FPS · Повторов · {status.duplicates ?? 0}</p>}
                {status.autoInput && active && !target60 && <p className="pv-cadence">{status.cadenceLocked ? `Авто определило ${status.input} FPS` : status.cadenceError ? "Авто-FPS недоступен · выберите FPS вручную" : "Определяю частоту источника…"}</p>}
              </div>
              <div className="pv-session-actions">
                <p className="pv-source-status" data-error={Boolean(notice) || status.phase === "error"} role="status">
                  {notice || (waitingForSource(status) ? "Переключитесь в выбранное окно для вывода RTX." : status.phase === "idle" && selection ? "Готово к запуску." : status.message)}
                </p>
                <Button data-action-motion={active ? "stop" : settings.streamer ? "stream" : "start"} variant="default" size="launch" type="button" onClick={toggle} disabled={!ready || (!active && (!selection || loadingSources)) || busy}>
                  {active ? <Square size={17} /> : <Play size={17} />}{active ? (status.streamer ? "Остановить вывод" : "Остановить RTX") : busy ? "Подождите…" : settings.streamer ? "Открыть окно для OBS" : "Включить RTX"}
                </Button>
                {!embedded && <ExportStudio settings={settings} nrAvailable={nrAvailable} active={active||busy} ready={ready}/>}
                <div className="pv-hotkey">
                  <Keyboard size={17} aria-hidden="true" />
                  <Button variant="ghost" type="button" className="pv-key-button" data-action-motion="hotkey" onClick={() => { play("hotkey"); setEditingHotkey(true); }} onBlur={() => { if (editingHotkey && !writingHotkey.current) play("hotkeyCancel"); setEditingHotkey(false); }} onKeyDown={captureHotkey} disabled={!ready || active || busy} aria-label="Изменить горячую клавишу">
                    {editingHotkey ? "Нажмите сочетание…" : hotkey.map((key, index) => <kbd key={index}>{key}</kbd>)}
                  </Button>
                </div>
              </div>
            </Card>

            <Card aria-labelledby="metrics-title" className="pv-diagnostics">
              <div className="pv-section-head">
                <div className="pv-heading"><ChartNoAxesCombined size={20} aria-hidden="true" /><h2 id="metrics-title">Телеметрия</h2></div>
                <Switch data-action-motion="metrics" aria-label="Показывать телеметрию" checked={prefs.metrics} disabled={!ready} onCheckedChange={(metrics) => changePrefs({ metrics }, settingSound("metrics", metrics))} />
              </div>
              {prefs.metrics && <>
                <dl className="pv-metrics">
                  <Metric icon={ScanLine} label={currentFactor > 1 ? "Новые кадры" : "Захват"} value={displayNumber(status.captureFps)} unit="FPS" />
                  <Metric icon={Activity} label="Вывод" value={displayNumber(status.presentFps)} unit="FPS" />
                  <Metric icon={Clock3} label="До Present" value={displayNumber(status.latencyMs)} unit="мс" />
                </dl>
                <dl className="pv-facts">
                  <div><dt>Дисплей</dt><dd>{status.hz ? `${displayNumber(status.hz)} Гц` : "—"}</dd></div>
                  <div><dt>Обработка</dt><dd>{status.width ? `${status.width} × ${status.height}${status.hdrOutput ? " · HDR" : ""}` : "—"}</dd></div>
                  {status.nrWidth > 0 && <div><dt>DLSS 5 NR</dt><dd>{status.nrWidth} × {status.nrHeight} · {displayNumber(status.nrMs)} мс</dd></div>}
                  <div><dt>Сбросы задержки / пропуски</dt><dd>{status.width ? `${status.resets} / ${status.drops}` : "—"}</dd></div>
                </dl>
              </>}
              <Button variant="glass" type="button" className="w-full" data-action-motion="journal" disabled={!status.logAvailable} onClick={() => invoke("open_log").then(() => play("journal")).catch(report)}>
                <FileText size={15} />Открыть журнал
              </Button>
            </Card>
            <footer className="pv-footer">v{version}</footer>
          </aside>
        </div>
      </main>
    </div>
  );
}

function panelError(setNotice, error) {
  setNotice(String(error));
  invoke("feedback", { cue: "error" }).catch(() => {});
}

function CompactApp() {
  const [prefs, setPrefs] = useState(defaults);
  const [ready, setReady] = useState(false);
  const [pending, setPending] = useState(false);
  const [notice, setNotice] = useState("");
  const [status, setStatus] = useCaptureStatus(true, setNotice);
  const [nrAvailable, setNrAvailable] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const resizingDetails = useRef(false);
  const expandRevision = useRef(0);
  const drag = useRef(null);
  const dragQueue = useRef(Promise.resolve());
  const systemDark = useMedia(windowsTheme);
  const reduced = useMedia(reducedMotion);
  const dark = prefs.theme === "dark" || (prefs.theme === "system" && systemDark);
  const { settings } = prefs;

  useGlass(prefs.motion && !reduced);
  useControlFeedback(ready && prefs.sound, prefs.motion && !reduced);
  usePalette(prefs,dark);

  useEffect(() => {
    let active = true;
    let preferenceEvent = false;
    let expandEvent = false;
    const subscription = listen("panevanta-preferences", ({ payload }) => {
      preferenceEvent = true;
      if (active) setPrefs(payload);
    });
    const visibility = listen("panevanta-panel-visibility", ({ payload }) => {
      if (active && !payload) cancelDrag();
    });
    const failures = listen("panevanta-error", ({ payload }) => {
      if (active) setNotice(String(payload));
    });
    const onVisibility = () => { if (document.hidden) cancelDrag(); };
    document.addEventListener("visibilitychange", onVisibility);
    const expand = listen("panevanta-expand", ({ payload }) => {
      if (!active) return;
      expandEvent = true;
      expandRevision.current += 1;
      cancelDrag();
      flushSync(() => {
        setExpanded(payload[0]);
        setStatus(payload[1]);
      });
    });
    Promise.all([subscription, expand]).then(() => Promise.all([
      invoke("preferences"), invoke("compact_expanded"), invoke("nr_available").catch(() => false),
    ])).then(([value, details, available]) => {
      if (!active) return;
      if (!preferenceEvent) setPrefs(value);
      if (!expandEvent) setExpanded(details);
      setNrAvailable(available);
      setReady(true);
    }).catch((error) => { if (active) setNotice(String(error)); });
    return () => {
      active = false;
      document.removeEventListener("visibilitychange", onVisibility);
      visibility.then((dispose) => dispose()).catch(() => {});
      failures.then((dispose) => dispose()).catch(() => {});
      subscription.then((dispose) => dispose()).catch(() => {});
      expand.then((dispose) => dispose()).catch(() => {});
    };
  }, []);

  async function edit(field, value) {
    setPending(true);
    try {
      const [updated, warning] = await invoke("update_quick", { edit: { field, value } });
      setPrefs(updated);
      setNotice(warning || "");
      if (updated.sound) invoke("feedback", { cue: settingSound(field, value) }).catch(() => {});
    } catch (error) { panelError(setNotice, error); }
    finally { setPending(false); }
  }

  async function toggleDetails() {
    if (resizingDetails.current || pending || !ready) return;
    resizingDetails.current = true;
    setPending(true);
    const revision = ++expandRevision.current;
    try {
      cancelDrag();
      await invoke("compact_details", { expanded: !expanded });
      if (revision !== expandRevision.current) return;
      flushSync(() => setExpanded(!expanded));
      if (prefs.sound) invoke("feedback", { cue: expanded ? "collapseDetails" : "expandDetails" }).catch(() => {});
    } catch (error) { panelError(setNotice, error); }
    finally { resizingDetails.current = false; setPending(false); }
  }

  function sendDrag(action) {
    dragQueue.current = dragQueue.current.then(() => invoke("drag_compact", { action }))
      .catch((error) => setNotice(String(error)));
    return dragQueue.current;
  }

  function cancelDrag() {
    if (!drag.current) return;
    drag.current = null;
    sendDrag("end");
  }

  function beginDrag(event) {
    if (event.button !== 0 || drag.current) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = { id: event.pointerId, x: event.screenX, y: event.screenY, moving: false, pending: false };
    sendDrag("begin");
  }

  function moveDrag(event) {
    const active = drag.current;
    if (!active || active.id !== event.pointerId) return;
    if (event.pointerType === "mouse" && !(event.buttons & 1)) return cancelDrag();
    if (active.x === event.screenX && active.y === event.screenY) return;
    active.x = event.screenX;
    active.y = event.screenY;
    active.pending = true;
    flushDrag(active);
  }

  function flushDrag(active) {
    if (drag.current !== active || active.moving || !active.pending) return;
    active.pending = false;
    active.moving = true;
    sendDrag("move").finally(() => {
      active.moving = false;
      flushDrag(active);
    });
  }

  function endDrag(event) {
    if (drag.current?.id !== event.pointerId) return;
    drag.current = null;
    sendDrag(event.type === "pointerup" ? "finish" : "end");
  }

  const disabled = !ready || pending || status.phase === "stopping";
  const active = status.phase === "running" || status.phase === "starting";
  async function changeCapture() {
    setPending(true);
    setNotice("");
    try {
      if (active) await invoke("stop");
      else await invoke("toggle", { startOnly: true });
      setStatus(await invoke("status"));
    } catch (error) {
      panelError(setNotice, error);
    } finally {
      setPending(false);
    }
  }
  const nrDisabled = disabled || !nrAvailable || !settings.nr;
  const effects = [
    ["vfg", "VFG", "Генерация кадров", settings.multiplier !== 1],
    ["sr", "RTX SR", "Суперразрешение", settings.sr],
    ["hdr", "RTX HDR", "Расширение диапазона", settings.hdr],
    ["nr", "DLSS 5", "DLSS 5 Neural Rendering", settings.nr && nrAvailable],
  ];
  const hdrWaiting = status.phase === "running" && settings.hdr && !status.hdrOutput;
  const failure = status.phase === "error" ? status.message : "";
  const message = notice || (waitingForSource(status) ? "Перейдите в выбранное окно для вывода RTX." : "") || (status.bypassed ? status.message : "") || status.nrError
    || (hdrWaiting ? status.message : "") || (status.nrLoading ? "Загрузка модели DLSS 5…" : "");

  return (
    <div className={expanded ? "pv-compact pv-compact-expanded" : "pv-compact"}>
      <header className="pv-compact-head">
        <div data-action-motion="drag" className="pv-compact-handle" onPointerDown={beginDrag} onPointerMove={moveDrag}
          onPointerUp={endDrag} onPointerCancel={endDrag} onLostPointerCapture={endDrag}>
          <GripHorizontal size={16} aria-hidden="true" />
          <h1>RTX Screen <span>Enhancer</span></h1>
        </div>
        <StatusChip status={status} />
        <IconButton data-action-motion={expanded ? "fold" : "expand"} label={expanded ? "Свернуть настройки" : "Все настройки"} icon={Settings2}
          aria-expanded={expanded} onClick={toggleDetails} disabled={!ready || pending} />
        <IconButton data-action-motion="full" label="Открыть основное окно" icon={PanelTop} onClick={() => invoke("show_full_settings").catch((error) => panelError(setNotice, error))} />
        <IconButton data-action-motion="hide" label="Свернуть в трей" icon={Minus} onClick={() => invoke("hide_compact").catch((error) => panelError(setNotice, error))} />
      </header>

      {expanded && ready ? <>{notice && <p className="pv-compact-notice" role="status">{notice}</p>}<App compactStatus={status} initialPrefs={prefs} initialNrAvailable={nrAvailable} onEmbeddedPrefs={setPrefs} /></> : <>
      {failure ? <p className="pv-panel-failure" role="alert">{failure}</p> :
      <dl className="pv-metrics pv-compact-metrics">
        <Metric label={status.factor > 1 ? "Новые кадры" : "Захват"} value={displayNumber(status.captureFps)} unit="FPS" icon={ScanLine} />
        <Metric label="Вывод" value={displayNumber(status.presentFps)} unit="FPS" icon={Activity} />
        <Metric label="Задержка" value={displayNumber(status.latencyMs)} unit="мс" icon={Clock3} />
      </dl>}

      <section className="pv-compact-effects" aria-label="Быстрые переключатели">
        {effects.map(([key, label, name, checked]) => (
          <div className="pv-compact-effect" data-enabled={checked} key={key} data-tooltip={key === "nr" && !nrAvailable ? "Требуется NVIDIA runtime DLSS 5 NR" : undefined}>
            <span>{label}</span><Switch data-effect-motion={key} aria-label={name} checked={checked} disabled={disabled || (key === "nr" && !nrAvailable)} onCheckedChange={(value) => edit(key, value)} />
          </div>
        ))}
      </section>

      <section className="pv-compact-fields" aria-label="Быстрые настройки">
        <Field id="quick-height" label="Обработка RTX" options={heights} value={settings.height} onChange={(v) => edit("height", Number(v))} disabled={disabled} />
        <Field id="quick-nr-resolution" label="Разрешение DLSS 5" options={nrResolutions} value={settings.nrResolution} onChange={(v) => edit("nrResolution", Number(v))} disabled={nrDisabled} />
        <Field id="quick-nr-style" label="Стиль NR" options={nrStyles} value={settings.nrStyle} onChange={(v) => edit("nrStyle", Number(v))} disabled={nrDisabled} />
        <label className="pv-compact-detail">
          <input data-action-motion="quick-detail" type="checkbox" checked={settings.nrDetail} disabled={nrDisabled} onChange={(event) => edit("nrDetail", event.target.checked)} />
          Лица и текстуры
        </label>
      </section>

      <footer className="pv-compact-footer">
        <span data-tooltip={message || undefined} role={message ? "status" : undefined}>{message || (status.nrMs ? `DLSS 5 · ${displayNumber(status.nrMs)} мс` : formatHotkey(prefs.hotkey).join(" + "))}</span>
        <Button data-action-motion={active ? "quick-stop" : "quick-start"} variant={active ? "glass" : "default"} type="button" disabled={disabled} onClick={changeCapture}>
          {active ? <Square size={13} /> : <Play size={13} />}
          {status.phase === "stopping" ? "Остановка…" : active ? "Стоп" : "Запуск RTX"}
        </Button>
      </footer>
      </>}
    </div>
  );
}

function TrayApp() {
  const [prefs, setPrefs] = useState(defaults);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState("");
  const [status, setStatus] = useCaptureStatus(true, setNotice, true);
  const [ready, setReady] = useState(false);
  const [initialized, setInitialized] = useState(false);
  const [startupError, setStartupError] = useState("");
  const [nrAvailable, setNrAvailable] = useState(false);
  const systemDark = useMedia(windowsTheme);
  const reduced = useMedia(reducedMotion);
  const dark = prefs.theme === "dark" || (prefs.theme === "system" && systemDark);
  const active = status.phase === "running" || status.phase === "starting";

  useGlass(prefs.motion && !reduced);
  useControlFeedback(ready && prefs.sound, prefs.motion && !reduced);
  usePalette(prefs,dark);

  useEffect(() => {
    let alive = true;
    let preferenceEvent = false;
    const subscription = listen("panevanta-preferences", ({ payload }) => {
      preferenceEvent = true;
      if (alive) { setPrefs(payload); setReady(true); setStartupError(""); }
    });
    subscription.then(() => invoke("preferences")).then((value) => {
      if (!alive) return;
      if (!preferenceEvent) setPrefs(value);
      setReady(true);
    }).catch((error) => { if (alive && !preferenceEvent) setStartupError(String(error)); })
      .finally(() => { if (alive) setInitialized(true); });
    invoke("nr_available").then((value) => { if (alive) setNrAvailable(value); }).catch(() => {});
    function close(event) {
      if (event.key === "Escape") invoke("tray_action", { action: "hide" }).catch(() => {});
    }
    window.addEventListener("keydown", close);
    return () => {
      alive = false;
      window.removeEventListener("keydown", close);
      subscription.then((dispose) => dispose()).catch(() => {});
    };
  }, []);

  useEffect(() => {
    if (!initialized) return;
    let alive = true;
    let reveal;
    let presenting = false;
    let requested = false;
    async function present() {
      requested = true;
      if (!alive || presenting) return;
      presenting = true;
      try {
        while (alive && requested) {
          requested = false;
          const visible = await invoke("panel_visible");
          if (!alive) return;
          let animation;
          if (!visible && document.documentElement.dataset.effects === "on" && !reducedMotion.matches) {
            reveal?.cancel();
            animation = document.querySelector(".pv-tray")?.animate([
              { transform: "none", opacity: .88 },
              { transform: "none", opacity: 1 },
            ], { duration: 145, easing: "ease-out", fill: "both" });
            if (animation) {
              reveal = animation;
              animation.pause();
              animation.currentTime = 0;
              animation.onfinish = () => {
                if (reveal === animation) reveal = undefined;
              };
            }
          }
          await invoke("present_tray");
          if (alive) animation?.play();
        }
      } catch (error) {
        reveal?.cancel();
        if (alive) setNotice(String(error));
      } finally {
        presenting = false;
      }
    }
    const opening = listen("panevanta-tray-opening", ({ payload }) => {
      if (!alive) return;
      // Render the current action and any failure before the first visible frame.
      flushSync(() => {
        setNotice("");
        setStatus(payload);
      });
      present();
    });
    opening.then(() => { if (alive) return invoke("tray_ready"); })
      .catch((error) => { if (alive) setNotice(String(error)); });
    return () => {
      alive = false;
      reveal?.cancel();
      opening.then((stop) => stop()).catch(() => {});
    };
  }, [initialized]);

  async function edit(field, value) {
    setBusy(true);
    try {
      const [updated, warning] = await invoke("update_quick", { edit: { field, value } });
      setPrefs(updated);
      setNotice(warning || "");
      if (updated.sound) invoke("feedback", { cue: settingSound(field, value) }).catch(() => {});
    } catch (error) { panelError(setNotice, error); }
    finally { setBusy(false); }
  }

  async function action(key) {
    setBusy(true);
    setNotice("");
    try {
      await invoke("tray_action", { action: key });
    }
    catch (error) { panelError(setNotice, error); }
    finally { setBusy(false); }
  }

  const effects = [
    ["vfg", "VFG", "Генерация кадров", prefs.settings.multiplier !== 1, Layers3],
    ["sr", "RTX SR", "Суперразрешение", prefs.settings.sr, Expand],
    ["hdr", "RTX HDR", "Динамический диапазон", prefs.settings.hdr, Sun],
    ["nr", "DLSS 5", nrAvailable ? "Neural Rendering" : "Требуется NVIDIA runtime", prefs.settings.nr && nrAvailable, Sparkles],
  ];
  return (
    <main className="pv-tray" aria-label="Меню системного трея">
      <header className="pv-tray-head">
        <BrandMark size={34} />
        <div className="pv-tray-identity"><h1>RTX Screen<br/>Enhancer</h1><span>{statusLabel(status)}</span></div>
        <Button data-action-motion={active ? "tray-stop" : "tray-start"} variant="default" type="button" onClick={() => action(active ? "stop" : "start")} disabled={!ready || busy || status.phase === "stopping"}>
          {active ? <Square size={13} /> : <Play size={13} />}{active ? "Стоп" : "Запуск"}
        </Button>
        <IconButton data-action-motion="tray-close" label="Закрыть меню трея" icon={X} onClick={() => action("hide")} />
      </header>
      {(notice || startupError || status.phase === "error") && <p className="pv-panel-failure" role="alert">
        {notice || startupError || status.message}
      </p>}
      <section className="pv-tray-effects" aria-label="Эффекты">
        {effects.map(([key, label, title, checked, Icon]) => (
          <div className="pv-tray-effect" key={key} data-enabled={checked}>
            <Icon size={17} aria-hidden="true" /><span>{label}<small>{title}</small></span>
            <Switch data-effect-motion={key} aria-label={label} checked={checked} disabled={!ready || busy || status.phase === "stopping" || (key === "nr" && !nrAvailable)} onCheckedChange={(value) => edit(key, value)} />
          </div>
        ))}
      </section>
      <nav className="pv-tray-actions" aria-label="Окна">
        <button data-action-motion="tray-mini" data-glass className="pv-tray-primary" type="button" disabled={busy} onClick={() => action("compact")}><Scan size={16} aria-hidden="true" />Компактная панель<ArrowRight size={15} aria-hidden="true" /></button>
        <button data-action-motion="tray-settings" data-glass type="button" disabled={busy} onClick={() => action("settings")}><Settings2 size={16} aria-hidden="true" />Все настройки<ArrowRight size={15} aria-hidden="true" /></button>
        <button data-action-motion="tray-main" data-glass className="pv-tray-main" type="button" disabled={busy} onClick={() => action("main")}><PanelTop size={16} aria-hidden="true" />Основное окно<ArrowRight size={15} aria-hidden="true" /></button>
        <button data-action-motion="tray-exit" data-glass className="pv-tray-exit" type="button" disabled={busy} onClick={() => action("quit")}><X size={16} aria-hidden="true" />Выход</button>
      </nav>
    </main>
  );
}

const windowLabel = appWindow?.label;
if (windowLabel === "compact" || windowLabel === "tray") document.documentElement.dataset.window = windowLabel;
const rootElement = document.getElementById("root");
installTooltips();
const effectMotion = {
  vfg: { transform: "translateX(3px) scaleX(1.12)" },
  sr: { transform: "scale(1.15)" },
  hdr: { transform: "translateY(-2px) scale(1.08)", filter: "brightness(1.25)" },
  nr: { transform: "rotate(-9deg) scale(1.1)" },
};
const effectOffMotion = {
  vfg: { transform: "translateX(-3px) scaleX(.88)" },
  sr: { transform: "scale(.84)" },
  hdr: { transform: "translateY(2px) scale(.94)", filter: "brightness(.76)" },
  nr: { transform: "rotate(9deg) scale(.9)" },
};
const actionMotion = {
  "nr-mask": { transform: "rotate(-15deg) scale(.84)" },
  "nr-ui": { transform: "translateY(-2px) scale(1.09)" },
  "nr-detail": { transform: "rotate(14deg) scale(1.1)" },
  "quick-detail": { transform: "translateX(1px) scale(.87)" },
  "tune-vfg": { transform: "translateX(2px) scaleX(1.09)" },
  "tune-sr": { transform: "scale(1.17)" },
  "tune-hdr": { transform: "translateY(-1px) scale(1.08)", filter: "brightness(1.25)" },
  "tune-nr": { transform: "rotate(-12deg) scale(1.12)" },
  settings: { transform: "rotate(12deg)" },
  hotkey: { transform: "translateY(2px) scaleY(.84)" },
  journal: { transform: "translateX(2px) rotate(-7deg)" },
  sound: { transform: "scaleX(.83) rotate(-8deg)" },
  motion: { transform: "rotate(24deg) scale(1.1)" },
  "theme-cycle": { transform: "rotate(52deg) scale(.82)" },
  streamer: { transform: "scale(1.2,.94)" },
  metrics: { transform: "scale(1,1.22)" },
  "pref-sound": { transform: "translateY(-1px) scaleX(1.17)" },
  "pref-motion": { transform: "rotate(-5deg) scale(1.064)" },
  pin: { transform: "translateY(-2px) scale(.96)" },
  expand: { transform: "rotate(15deg) scale(1.08)" },
  fold: { transform: "rotate(-18deg) scale(.9)" },
  tune: { transform: "scale(1.18,.93)" },
  start: { transform: "translateX(3px) scale(1.09)" },
  stream: { transform: "translateX(2px) scaleX(1.2)" },
  stop: { transform: "scale(.78)" },
  "quick-start": { transform: "translateX(2px) scale(1.08)" },
  "quick-stop": { transform: "scale(.72) rotate(8deg)" },
  "tray-start": { transform: "translateX(2px) rotate(-5deg)" },
  "tray-stop": { transform: "scale(.77) rotate(-7deg)" },
  "tune-start": { transform: "scale(.96,1.035)" },
  "tune-cancel": { transform: "scale(.97,.93)" },
  "tune-retry": { transform: "translateX(-2px) scale(.98)" },
  "tune-apply": { transform: "translateY(-2px) scale(1.02)" },
};
const controlAnimations = new WeakMap();
function animateFeedback(element, frame, duration) {
  if (!element || !frame || document.documentElement.dataset.effects !== "on" || reducedMotion.matches) return;
  controlAnimations.get(element)?.cancel();
  controlAnimations.set(element, element.animate(
    [{}, { ...frame, offset: .45 }, {}], { duration, easing: "ease-out" },
  ));
}
// Radix menus and dialogs are mounted outside #root.
document.addEventListener("click", (event) => {
  if (document.documentElement.dataset.effects !== "on" || reducedMotion.matches) return;
  const control = event.target.closest?.("[data-effect-motion], [data-action-motion]");
  if (!control || control.disabled) return;
  const indicator = control.closest(".pv-effect, .pv-tray-effect, .pv-compact-effect")
    ?.querySelector(".pv-icon-frame svg, :scope > svg, :scope > span")
    ?? control.closest(".pv-stream-mode")?.querySelector(".pv-stream-icon svg")
    ?? control.closest(".pv-pref-row")?.querySelector("b")
    ?? control.querySelector("svg") ?? control;
  const frame = effectMotion[control.dataset.effectMotion] ?? actionMotion[control.dataset.actionMotion];
  if (!frame) return;
  if (control.type === "checkbox") {
    animateFeedback(control, control.checked ? frame : { ...frame, opacity: .52 }, control.checked ? 162 : 132);
    return;
  }
  const active = control.dataset.effectMotion && control.getAttribute("aria-checked") === "true";
  animateFeedback(indicator, active ? { ...effectOffMotion[control.dataset.effectMotion], opacity: .76 } : frame, active ? 145 : 180);
}, { capture: true });
if (desktop && windowLabel !== "tray") {
  let reveal;
  listen("panevanta-window-opened", () => {
    reveal?.cancel();
    if (document.documentElement.dataset.effects !== "on" || reducedMotion.matches) return;
    if (windowLabel === "compact") {
      reveal = rootElement.querySelector(".pv-compact")?.animate([
        { opacity: .66, transform: "translate(3px,-4px) scale(.94,.91)", transformOrigin: "90% 8%" },
        { opacity: 1, transform: "none", transformOrigin: "90% 8%" },
      ], { duration: 168, easing: "cubic-bezier(.16,.78,.26,1)" });
      return;
    }
    reveal = rootElement.querySelector(".pv-main")?.animate([
      { opacity: .76, translate: "0 5px" },
      { opacity: 1, translate: "none" },
    ], { duration: 140, easing: "cubic-bezier(.2,.7,.22,1)" });
  }).catch(() => {});
}
createRoot(rootElement).render(windowLabel === "compact" ? <CompactApp /> : windowLabel === "tray" ? <TrayApp /> : <App />);
if(desktop&&windowLabel==="main"){
 const syncCorners=()=>appWindow.isMaximized?.().then(v=>document.documentElement.dataset.maximized=String(v)).catch(()=>{});
 window.addEventListener("resize",syncCorners);syncCorners()
}
