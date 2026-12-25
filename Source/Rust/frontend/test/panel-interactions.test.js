import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { setImmediate as tick } from "node:timers/promises";
import { buildSync } from "esbuild";
import { JSDOM } from "jsdom";
import { act } from "react";
import { controlNames, controlSlot, hoverMotion, optionSlot } from "../src/lib/feedback.js";

const require = createRequire(import.meta.url);
const src = readFileSync(new URL("../src/main.jsx", import.meta.url), "utf8")
  .replace(/import "[^"]+\.css";/g, "")
  .replace("createRoot(rootElement).render(", "(window.root = createRoot(rootElement)).render(");
const bundle = buildSync({
  stdin: { contents: src, loader: "jsx", resolveDir: fileURLToPath(new URL("../src/", import.meta.url)) },
  bundle: true, write: false, packages: "external", format: "cjs", platform: "node",
  jsx: "automatic", loader: { ".png": "dataurl" }, define: { __PANE_VERSION__: '"test"' }
}).outputFiles[0].text;

const mockStatus = { phase: "idle", message: "ready", overlay: false };
const video = { id: { screen: false, handle: 177 }, label: "Видео" };
const screen = { id: { screen: true, handle: 75 }, label: "Экран 1" };
const preferences = {
  settings: { input: 30, multiplier: 2, quality: 1, sr: true, scale: 1.5, hdr: true,
    peak: 508, nr: true, nrStyle: 0, nrDetail: true, nrPasses: 1, nrResolution: 480, nrSkin: 75,
    nrTone: 50, nrStructure: 60, nrUiCorrection: true, nrAutoMask: false, height: 900, streamer: false },
  sound: true, metrics: true, motion: true, theme: "light", hotkey: "Alt+KeyS",
  lastMultiplier: 2, sourceModeScreen: false, mainOnTop: false,
};

// Use the real React/Radix components. Only replace the desktop transport and
// animation clock. This fixture never opens a capture device or touches a profile.
async function mount(t, label, options = {}) {
  const host = new JSDOM('<html><body><div id="root"></div></body></html>', { pretendToBeVisual: true, url: "https://app.invalid/" });
  const win = host.window;
  const handlers = new Map(), calls = [], animations = [];
  Object.assign(globalThis, { window: win, document: win.document, IS_REACT_ACT_ENVIRONMENT: true });
  for (const key of ["Node", "Element", "NodeFilter", "HTMLElement", "HTMLLabelElement", "HTMLInputElement",
    "HTMLSelectElement", "HTMLFormElement", "HTMLButtonElement", "SVGElement", "MutationObserver", "Event", "CustomEvent",
    "KeyboardEvent", "MouseEvent", "PointerEvent", "DocumentFragment", "getComputedStyle", "requestAnimationFrame", "cancelAnimationFrame"]) {
    globalThis[key] = win[key];
  }
  globalThis.ResizeObserver = win.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
  win.matchMedia = (query) => ({ matches: Boolean(options.reduced && query.includes("reduced-motion")), addEventListener() {}, removeEventListener() {} });
  win.__TAURI_INTERNALS__ = {};
  win.HTMLElement.prototype.scrollIntoView = () => {};
  win.HTMLElement.prototype.hasPointerCapture = () => false;
  win.HTMLElement.prototype.setPointerCapture = () => {};
  win.HTMLElement.prototype.releasePointerCapture = () => {};
  win.Element.prototype.animate = function (frames, timing) {
    const entry = { target: this, frames, timing, plays: 0, pause() {}, play() { this.plays++; }, cancel() { this.cancelled = true; } };
    animations.push(entry);
    return entry;
  };
  let prefs = structuredClone(preferences);
  Object.assign(prefs, options.prefs || {});
  let status = options.status ?? mockStatus;
  const emit = (name, payload, target = label) => {
    for (const [handler, registered] of handlers.get(name) || []) {
      if (!registered || target === registered) handler({ payload });
    }
  };
  const invoke = async (name, args) => {
    calls.push([name, args]);
    if (typeof options[name] === "function") return options[name](args);
    switch (name) {
      case "palette_icon": case "open_boosty": return;
      case "preferences": return structuredClone(prefs);
      case "nr_available": return true;
      case "panel_visible": return label !== "tray";
      case "compact_expanded": return options.expanded ?? false;
      case "sources": return [[screen, video], { id: video.id, revision: 1 }];
      case "status": case "status_summary": return status;
      case "toggle": status = { phase: "running", overlay: true }; break;
      case "stop": status = mockStatus; break;
      case "update_preferences": Object.assign(prefs, args); return [structuredClone(prefs), null];
      case "update_quick": prefs.settings[args.edit.field] = args.edit.value; return [structuredClone(prefs), null];
      case "compact_details": case "panel_ready": case "feedback": case "sync_panel_focus":
      case "hide_compact": case "peak_input": case "show_full_settings": case "show_compact_panel":
      case "tray_action": case "tray_ready": case "present_tray": break;
      default: throw Error("Unexpected IPC " + name);
    }
  };
  const mocks = {
    "@tauri-apps/api/core": { invoke },
    "@tauri-apps/api/window": { getCurrentWindow: () => ({ label }) },
    "@tauri-apps/api/event": { async listen(key, fn, options) {
      if (!handlers.has(key)) handlers.set(key, new Map());
      handlers.get(key).set(fn, options?.target);
      return () => handlers.get(key).delete(fn);
    }},
  };
  const run = async (fn) => act(async () => { await fn(); await tick(); });
  const one = (selector) => {
    const result = document.querySelector(selector);
    assert.ok(result, "Missing control " + selector);
    return result;
  };
  const byName = (name) => one('[data-action-motion="' + name + '"]');
  const fire = (el, type, fields = {}) => el.dispatchEvent(new win.PointerEvent(type, { bubbles: true, cancelable: true, pointerType: "mouse", ...fields }));
  const change = (el, value) => {
    Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value").set.call(el, String(value));
    el.dispatchEvent(new win.Event("input", { bubbles: true }));
  };
  t.after(async () => {
    await act(async () => { win.root?.unmount(); await tick(); });
    host.window.close();
  });
  await run(() => new Function("require", bundle)((name) => mocks[name] ?? require(name)));
  await run(tick);
  return { one, byName, calls, run, fire, change, emit, animations, prefs, handlers, win,
    commands: (name) => calls.filter(([cmd]) => cmd === name).map(([, args]) => args),
    cues: () => calls.filter(([cmd]) => cmd === "feedback").map(([, args]) => args.cue) };
}

function verifyControls() {
  const buttons = [...document.querySelectorAll('button, summary, input:not([type=hidden]):not([aria-hidden=true])')]
    .filter((el) => !el.matches('[data-radix-focus-guard], [aria-hidden=true]'));
  assert.ok(buttons.length >= 8);
  for (const item of buttons) {
    assert.ok(controlSlot(item), "No response for " + item.outerHTML.slice(0, 240));
  }
}

test("Boosty opens the creator page through the dedicated native command", async (t) => {
  const ui = await mount(t, "main");
  const support = ui.byName("boosty");
  assert.match(support.getAttribute("aria-label"), /Shalfey-Predskazatel/);
  assert.ok(controlSlot(support));
  await ui.run(() => support.click());
  assert.equal(ui.commands("open_boosty").length, 1);
});

test("adaptive 60 shows the target and actual input independently", async (t) => {
  await mount(t, "main", {
    prefs: { settings: { ...preferences.settings, multiplier: 9, input: 0 }, lastMultiplier: 9 },
    status: { phase: "running", factor: 9, input: 60, captureFps: 12, presentFps: 60, duplicates: 47, overlay: true }
  });
  const text = document.body.textContent;
  assert.match(text, /По смене кадров/);
  assert.match(text, /Повторов · 47/);
  assert.doesNotMatch(text, /9×|540 FPS/);
});

test("sound and motion slot names are stable and collision free", () => {
  assert.equal(new Set(controlNames).size, controlNames.length);
  assert.ok(controlNames.length < 128);
  const motions = controlNames.map((_, i) => JSON.stringify(hoverMotion(i + 1)));
  assert.equal(new Set(motions).size, motions.length);
});

test("main panel, radio styles, slider and titlebar use their own feedback", async (t) => {
  const ui = await mount(t, "main");
  verifyControls();
  for (const key of ["b", "c", "a"]) {
    const input = ui.byName("style-" + key);
    const n = ui.animations.length;
    await ui.run(() => ui.fire(input, "pointerover"));
    assert.ok(ui.animations.length > n);
    assert.ok(ui.animations.at(-1).target === input.nextElementSibling.firstElementChild, "Only the letter should pulse");
    await ui.run(() => input.click());
    assert.ok(input.checked);
    assert.ok(ui.cues().includes("nrStyle" + key.toUpperCase()));
  }
  const tone = ui.one("#nr-tone");
  await ui.run(() => ui.change(tone, 77));
  await ui.run(() => ui.fire(tone, "pointerup"));
  assert.equal(ui.prefs.settings.nrTone, 77);
  assert.ok(ui.cues().includes("nrTone"));
  await ui.run(() => ui.byName("theme-cycle").click());
  assert.equal(document.documentElement.dataset.theme, "dark");
  assert.ok(ui.cues().includes("themeDark"));
  await ui.run(() => ui.byName("mini").click());
  assert.equal(ui.commands("show_compact_panel").length, 1);
});

test("compact start and stop use explicit actions and synchronise the expanded view", async (t) => {
  const ui = await mount(t, "compact");
  verifyControls();
  await ui.run(() => ui.byName("quick-start").click());
  assert.deepEqual(ui.commands("toggle"), [{ startOnly: true }]);
  await ui.run(() => ui.byName("quick-stop").click());
  assert.equal(ui.commands("stop").length, 1);
  await ui.run(() => ui.byName("expand").click());
  assert.equal(ui.commands("compact_details")[0].expanded, true);
  assert.equal(ui.one("#peak-nits").value, "508");
  assert.equal(ui.one("#nr-tone").value, "50");
  await ui.run(() => ui.byName("fold").click());
  assert.ok(ui.byName("quick-start"));
  assert.equal(ui.commands("compact_details")[1].expanded, false);
  await ui.run(() => ui.emit("panevanta-expand", [false, { phase: "running", overlay: false }]));
  assert.ok(ui.byName("quick-stop"));
  assert.match(document.body.textContent, /Ожидание окна/);
  assert.equal(ui.one(".pv-status-chip").dataset.phase, "waiting");
  await ui.run(() => ui.byName("full").click());
  assert.equal(ui.commands("show_full_settings").length, 1);
});

test("manual HDR entry during processing restores focus and rejects invalid edits", async (t) => {
  const ui = await mount(t, "compact", { expanded: true, status: { phase: "running", overlay: true } });
  const input = ui.one("#peak-nits");
  const enter = () => ui.fire(input, "pointerdown", { button: 0 });
  await ui.run(enter);
  assert.ok(document.activeElement === input, "Expected HDR focus, saw " + document.activeElement?.tagName
    + " after " + JSON.stringify(ui.commands("peak_input")));
  await ui.run(() => ui.change(input, 350));
  await ui.run(() => input.blur());
  assert.equal(ui.prefs.settings.peak, 350);
  assert.deepEqual(ui.commands("peak_input"), [{ editing: true }, { editing: false }]);
  await ui.run(enter);
  await ui.run(() => ui.change(input, 119));
  await ui.run(() => input.blur());
  assert.equal(ui.prefs.settings.peak, 350);
  assert.equal(input.value, "350");
  assert.ok(ui.cues().includes("inputReject"));
  await ui.run(enter);
  await ui.run(() => ui.change(input, 900));
  await ui.run(() => input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
  assert.equal(ui.prefs.settings.peak, 350);
  assert.equal(input.value, "350");
  assert.equal(ui.commands("peak_input").at(-1).editing, false);
});

test("tray shows the current action before its single smooth reveal", async (t) => {
  const ui = await mount(t, "tray");
  verifyControls();
  await ui.run(() => ui.emit("panevanta-tray-opening", { phase: "running" }));
  assert.ok(ui.byName("tray-stop"));
  assert.equal(ui.commands("present_tray").length, 1);
  assert.equal(ui.animations.filter((item) => item.plays).length, 1);
  const reveal = ui.animations.find((item) => item.plays);
  assert.equal(reveal.frames.at(-1).transform, "none");
  reveal.onfinish();
  assert.ok(!reveal.cancelled);
  await ui.run(() => ui.byName("tray-stop").click());
  assert.deepEqual(ui.commands("tray_action"), [{ action: "stop" }]);
});

test("mute and reduced motion block cues and animations even in the tray", async (t) => {
  const ui = await mount(t, "tray", { prefs: { sound: false }, reduced: true });
  await ui.run(() => ui.emit("panevanta-tray-opening", mockStatus));
  await ui.run(() => ui.fire(ui.byName("tray-start"), "pointerover"));
  await ui.run(() => ui.one('[data-effect-motion="sr"]').click());
  assert.equal(ui.commands("present_tray").length, 1);
  assert.deepEqual(ui.cues(), []);
  assert.deepEqual(ui.animations, []);
});

test("the first settings snapshot cannot undo a more recent expansion or edit", async (t) => {
  const prefs = Promise.withResolvers(), size = Promise.withResolvers();
  const ui = await mount(t, "compact", { preferences: () => prefs.promise, compact_expanded: () => size.promise });
  await ui.run(() => {
    ui.emit("panevanta-preferences", { ...preferences, settings: { ...preferences.settings, peak: 415 } });
    ui.emit("panevanta-expand", [true, mockStatus]);
    size.resolve(false);
    prefs.resolve(preferences);
  });
  assert.equal(ui.one("#peak-nits").value, "415");
  assert.equal(ui.one("#nr-tone").disabled, false);
  assert.ok(ui.byName("fold"));
  assert.ok(ui.byName("start"));
});

test("a late status after hiding cannot overwrite a new tray action", async (t) => {
  const first = Promise.withResolvers();
  const ui = await mount(t, "tray", { panel_visible: () => true, status_summary: () => first.promise });
  await ui.run(() => {
    ui.emit("panevanta-panel-visibility", false);
    ui.emit("panevanta-tray-opening", { phase: "running" });
    first.resolve(mockStatus);
  });
  assert.ok(ui.byName("tray-stop"));
  assert.equal(ui.commands("status_summary").length, 1);
});

test("rapid hover cannot replace a click tone or sound for disabled elements", async (t) => {
  const ui = await mount(t, "main");
  await ui.run(() => {
    const button = ui.byName("settings");
    ui.fire(button, "pointerover");
    ui.fire(button.firstElementChild, "pointerover", { relatedTarget: button });
    ui.fire(ui.byName("journal"), "pointerover");
    ui.fire(ui.byName("theme-cycle"), "pointerover");
    ui.byName("theme-cycle").click();
  });
  assert.deepEqual(ui.cues(), ["hover", "themeDark"]);
  assert.notEqual(ui.commands("feedback")[0].variant, 0);
  assert.ok(ui.byName("journal").disabled);
});

test("settings and tune dialogs respond in portals and close after the owner is hidden", async (t) => {
  const ui = await mount(t, "main");
  await ui.run(() => ui.byName("settings").click());
  assert.ok(ui.one('[role="dialog"][data-mode="settings"]'));
  verifyControls();
  await ui.run(() => ui.byName("pin").click());
  assert.ok(ui.cues().includes("pinOn"));
  await ui.run(() => ui.byName("close-settings").click());
  assert.ok(ui.cues().includes("settingsClose"));
  await ui.run(() => ui.byName("tune").click());
  assert.ok(ui.one('[role="dialog"][data-mode="tune"]'));
  verifyControls();
  await ui.run(() => ui.emit("panevanta-panel-visibility", false));
  assert.ok(!document.querySelector('[role="dialog"]'));
});

test("combo boxes have opening and dismissal feedback without a duplicate on commit", async (t) => {
  const ui = await mount(t, "main");
  const open = () => ui.fire(ui.one("#input"), "pointerdown", { button: 0 });
  await ui.run(open);
  assert.ok(ui.one('[role="listbox"]'));
  assert.ok(ui.cues().includes("menuOpen"));
  await ui.run(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
  assert.ok(ui.cues().includes("menuClose"));
  await ui.run(open);
  const option = [...document.querySelectorAll('[role="option"]')].find(el => el.textContent === "75 FPS");
  assert.ok(Boolean(option), "75 FPS missing from picker");
  await ui.run(() => option.click());
  assert.equal(ui.prefs.settings.input, 75);
  assert.deepEqual(ui.cues(), ["menuOpen", "menuClose", "menuOpen", "inputRate"]);
});

test("stopping in main stays live when the compact panel or tray hides", async (t) => {
  let phase = "stopping";
  const ui = await mount(t, "main", { status: () => ({ phase }) });
  assert.equal(ui.one(".pv-status-chip").dataset.phase, "stopping");
  await ui.run(() => {
    ui.emit("panevanta-panel-visibility", false, "compact");
    ui.emit("panevanta-panel-visibility", false, "tray");
    phase = "idle";
    ui.emit("panevanta-finished");
  });
  assert.equal(ui.one(".pv-status-chip").dataset.phase, "idle");
  assert.ok(!ui.byName("start").disabled);
});

test("external preference event wins against stale initial main read", async (t) => {
  const read = Promise.withResolvers();
  const ui = await mount(t, "main", { preferences: () => read.promise });
  await ui.run(() => {
    ui.emit("panevanta-preferences", { ...preferences, settings: { ...preferences.settings, peak: 433 } });
    read.resolve(preferences);
  });
  assert.equal(ui.one("#peak-nits").value, "433");
});

test("external collapse wins against a delayed native expansion response", async (t) => {
  const size = Promise.withResolvers();
  const ui = await mount(t, "compact", { compact_details: () => size.promise });
  await ui.run(() => ui.byName("expand").click());
  await ui.run(() => {
    ui.emit("panevanta-expand", [false, mockStatus]);
    size.resolve();
  });
  assert.ok(!ui.byName("expand").disabled);
  assert.ok(!ui.cues().includes("expandDetails"));
});

test("tray actions remain visible on preference failure, with settings edits disabled", async (t) => {
  const ui = await mount(t, "tray", { preferences: () => Promise.reject(new Error("profile failure")) });
  await ui.run(() => ui.emit("panevanta-tray-opening", mockStatus));
  assert.equal(ui.commands("tray_ready").length, 1);
  assert.equal(ui.commands("present_tray").length, 1);
  assert.match(ui.one('[role="alert"]').textContent, /profile failure/);
  assert.ok(ui.one('[data-effect-motion="vfg"]').disabled);
  assert.ok(!ui.byName("tray-exit").disabled);
});

test("each visible round checkbox has a distinct press motion and sound", async (t) => {
  const ui = await mount(t, "main");
  const frames = new Set(), cues = new Set();
  for (const name of ["nr-mask", "nr-ui", "nr-detail", "tune-vfg", "tune-sr", "tune-hdr", "tune-nr"]) {
    if (name === "tune-vfg") await ui.run(() => ui.byName("tune").click());
    const input = ui.byName(name);
    const n = ui.animations.length;
    await ui.run(() => input.click());
    const effect = ui.animations.slice(n).find((entry) => entry.target === input);
    assert.ok(Boolean(effect), name);
    frames.add(effect.frames[1].transform);
    cues.add(ui.cues().at(-1));
  }
  assert.equal(frames.size, 7);
  assert.equal(cues.size, 7);
});

test("static menu rows never share a hover signature with another menu", () => {
  const counts = { input: 15, height: 4, multiplier: 7, quality: 3, scale: 4,
    "peak-mode": 2, "nr-resolution": 7, "nr-passes": 3, theme: 3, "tune-goal": 12,
    "quick-height": 4, "quick-nr-resolution": 7, "quick-nr-style": 3, source: 54 };
  const variants = Object.entries(counts).flatMap(([name, n]) => Array.from({ length: n }, (_, index) => optionSlot(name, index)));
  assert.equal(new Set(variants).size, variants.length);
  assert.equal(Math.max(...variants), 255);
});


for (const photo of [true,false]) test("file export sends isolated settings for "+(photo?"image":"video"),async(t)=>{
 const ui=await mount(t,"main",{
  export_status:()=>({busy:false,status:null}),
  export_pick:()=>({path:"D:/media/source",folder:"D:/media",info:{photo,width:640,height:360,rate:24,codec:photo?"png":"hevc"}}),
  export_start:()=>null
 });
 await ui.run(()=>ui.byName("export").click());
 assert.equal(ui.commands("export_pick").length,1);
 assert.equal(Boolean(document.querySelector("#export-fps")),!photo);
 await ui.run(()=>ui.byName("export-hdr").click());
 verifyControls();
 await ui.run(()=>ui.byName("export-run").click());
 const [{job}]=ui.commands("export_start");
 assert.equal(job.format,photo?"avif":"hevc");
 assert.equal(job.settings.hdr,true);
 assert.equal(job.input,"D:/media/source");
 assert.equal(ui.commands("update_preferences").length,0);
});

test("drop opens the exporter and forwards a single path", async t=>{
  const ui=await mount(t,"main",{export_status:()=>({busy:false}),export_pick:()=>({path:"D:/фото 1.png",folder:"D:/",info:{photo:true,width:640,height:360,codec:"png"}})});
  await ui.run(()=>ui.emit("panevanta-export-files",["D:/фото 1.png"]));
  assert.deepEqual(ui.commands("export_pick"),[{folder:false,dropped:"D:/фото 1.png"}]);
  assert.ok(ui.one(".exp-source"));
});

for (const sound of [true,false]) test("export cues respect sound, including completion "+sound,async t=>{
 let done=false;
 const ui=await mount(t,"main",{prefs:{sound},export_pick:()=>({path:"D:/image.png",folder:"D:/",info:{photo:true,width:320,height:180,codec:"png"}}),
  export_start:()=>{done=true;},export_status:()=>({busy:false,status:done?{path:"D:/result.png"}:null})});
 await ui.run(()=>ui.byName("export").click());
 assert.equal(ui.commands("export_pick").length,1);
 await ui.run(()=>ui.byName("export-hdr").click());
 await ui.run(()=>ui.byName("export-run").click());
 assert.ok(ui.byName("export-show"));
 for(const cue of ["hdrOn","start","ready"]) assert.equal(ui.cues().filter(x=>x===cue).length,Number(sound),cue);
 await ui.run(()=>ui.byName("close-export").click());
 await ui.run(()=>ui.byName("export").click());
 assert.equal(ui.cues().filter(x=>x==="ready").length,Number(sound));
});

test("classic purple is the default and switching palette preserves brightness",async t=>{
 const ui=await mount(t,"main",{prefs:{theme:"dark"}});
 const root=document.documentElement;
 assert.equal(root.dataset.palette,"classic");
 assert.equal(root.dataset.theme,"dark");
 await ui.run(()=>ui.byName("settings").click());
 await ui.run(()=>ui.byName("palette").click());
 assert.equal(root.dataset.palette,"mono");
 assert.equal(root.dataset.theme,"dark");
 assert.equal(ui.commands("update_preferences").at(-1).classicPalette,false);
 await ui.run(()=>ui.byName("palette").click());
 assert.equal(root.dataset.palette,"classic");
 await ui.run(()=>ui.byName("close-settings").click());
 await ui.run(()=>ui.byName("theme-cycle").click());
 assert.equal(root.dataset.theme,"light");
 assert.equal(root.dataset.palette,"classic");
});
for(const label of ["compact","tray"]) test(label+" restores classic and follows preference events",async t=>{
 const ui=await mount(t,label,{prefs:{theme:"light",classicPalette:true}});
 assert.equal(document.documentElement.dataset.palette,"classic");
 await ui.run(()=>ui.emit("panevanta-preferences",{...ui.prefs,classicPalette:false,theme:"dark"}));
 assert.equal(document.documentElement.dataset.palette,"mono");
 assert.equal(document.documentElement.dataset.theme,"dark");
});

for (const [frames,total,label] of [[276,700000,"<0,1%"],[672,1000,"67,2%"],[0,0,null]]) {
 test("export progress in the themed footer "+frames,async t=>{
  const ui=await mount(t,"main",{export_pick:()=>({path:"D:/film.mp4",folder:"D:/",info:{photo:false,rate:24,width:640,height:360,codec:"av1"}}),export_status:()=>({busy:true,status:{stage:"Обработка",frames,total}})});
  await ui.run(()=>ui.byName("export").click());
  const bar=document.querySelector(".exp-footer progress");
  assert.ok(bar);
  assert.equal(bar.getAttribute("aria-label"),"Ход экспорта");
  assert.equal(bar.max,100);
  if(label){
   assert.ok(bar.parentElement.textContent.includes(label));
   assert.equal(bar.value,Math.floor(1000*frames/total)/10);
  } else assert.equal(bar.hasAttribute("value"),false);
 });
}

test("export picker cancellation stays on main and allows retry",async t=>{
 const ui=await mount(t,"main",{export_pick:()=>null,export_status:()=>({busy:false})});
 for(let i=1;i<=2;i++){
  await ui.run(()=>ui.byName("export").click());
  assert.equal(ui.commands("export_pick").length,i);
  assert.equal(document.querySelector('[role="dialog"]'),null);
 }
});
test("export picker reports errors and allows selecting again",async t=>{
 let calls=0;
 const ui=await mount(t,"main",{export_pick:()=>{if(++calls===1)throw Error("Не удалось открыть");return {path:"D:/film.mp4",folder:"D:/",info:{photo:false,rate:24,width:640,height:360,codec:"av1"}}},export_status:()=>({busy:false})});
 await ui.run(()=>ui.byName("export").click());
 assert.match(document.querySelector('[role="alert"]').textContent,/Не удалось/);
 await ui.run(()=>ui.byName("export-source").click());
 assert.ok(ui.byName("export-run"));
});

test("restart continues a saved export without another file picker",async t=>{
 let resumed=false;
 const ui=await mount(t,"main",{export_status:()=>({busy:resumed,paused:!resumed,status:{stage:"Пауза",frames:90,total:100},job:{input:"D:/movie.mkv",format:"av1",fps:60}}),export_resume:()=>{resumed=true;}});
 await ui.run(()=>ui.byName("export").click());
 assert.equal(ui.commands("export_pick").length,0);
 await ui.run(()=>ui.one(".exp-controls button").click());
 assert.equal(ui.commands("export_resume").length,1);
});
for(const save of [true,false])test("exit waits for worker shutdown, save="+save,async t=>{
 let live=true;
 const stop=()=>{live=false;};
 const ui=await mount(t,"main",{export_status:()=>({busy:live,paused:!live&&save,status:{stage:"Обработка",frames:3,total:60}}),export_cancel:stop,export_pause:stop,export_exit:()=>null});
 await ui.run(()=>ui.emit("export-close-request",null));
 await ui.run(()=>document.querySelectorAll(".exp-decide button")[save?0:1].click());
 assert.equal(ui.commands(save?"export_pause":"export_cancel").length,1);
 assert.equal(ui.commands("export_exit").length,0);
 await ui.run(()=>new Promise(r=>setTimeout(r,400)));
 assert.equal(ui.commands("export_exit").length,1);
});


for(const common of [false,true])test("multiple files respect individual and common settings "+common,async t=>{
 const items=["a.mkv","b.mkv","c.png"].map((s,i)=>({path:"D:/"+s,folder:"D:/",info:{photo:i===2,width:640,height:360,rate:24,codec:i===2?"png":"av1"}}));
 const ui=await mount(t,"main",{export_pick:()=>({items}),export_status:()=>({busy:false}),export_start:()=>null});
 await ui.run(()=>ui.byName("export").click());
 if(!common)await ui.run(()=>ui.one(".batch-bar button[aria-label='Общие настройки']").click());
 await ui.run(()=>ui.byName("export-sr").click());
 await ui.run(()=>ui.byName("export-run").click());
 const [{job}]=ui.commands("export_start");
 assert.equal(job.settings.sr,false);
 assert.equal(job.queue.length,2);
 assert.equal(job.queue[0].settings.sr,!common);
 assert.equal(job.queue[1].format,"png");
 assert.equal(job.queue[1].settings.sr,true);
});
test("live speed updates the entire 42 item queue", async t=>{
 const items=Array.from({length:42},(_,i)=>({path:"D:/"+i+".mp4",folder:"D:/",info:{photo:false,width:1920,height:1080,rate:24,duration:3600,codec:"av1"}}))
 let busy=false
 const ui=await mount(t,"main",{export_pick:()=>({items}),export_status:()=>({busy,status:busy?{stage:"Обработка",count:42,index:1,total:86400,frames:43200,speed:12}:null}),export_start:()=>{busy=true}})
 await ui.run(()=>ui.byName("export").click())
 await ui.run(()=>ui.byName("export-run").click())
 await ui.run(()=>new Promise(r=>setTimeout(r,480)))
 const text=ui.one(".eta-live").textContent
 assert.match(text,/Файл ≈ 1 ч/)
 assert.match(text,/Вся очередь ≈ 83 ч/)
})
test("cleanup scans remembered folders and waits for confirmation",async t=>{
 const ui=await mount(t,"main",{export_pick:()=>({path:"D:/test"}),export_status:()=>({busy:false}),export_cleanup:()=>({count:1,bytes:2048})})
 await ui.run(()=>Array.from(document.querySelectorAll("button")).find(b=>b.textContent.includes("Очистить временные файлы")).click())
 assert.equal(ui.commands("export_pick").length,0)
 assert.equal(ui.commands("export_cleanup")[0].remove,false)
 await ui.run(()=>document.querySelectorAll(".exp-decision button")[1].click())
 assert.equal(ui.commands("export_cleanup")[1].remove,true)
})
test("user template is saved and selected by default",async t=>{
 const src={path:"D:/sample.mp4",folder:"D:/",info:{photo:false,width:640,height:360,rate:24,codec:"av1"}};
 const ui=await mount(t,"main",{export_pick:()=>src,export_status:()=>({busy:false})});
 await ui.run(()=>ui.byName("export").click());
 const input=ui.one(".templates input");
 await ui.run(()=>{Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype,"value").set.call(input,"Мой шаблон");input.dispatchEvent(new window.Event("input",{bubbles:true}))});
 await ui.run(()=>ui.one(".templates button").click());
 await ui.run(()=>ui.one(".templates button[aria-pressed]").click());
 const store=JSON.parse(window.localStorage.getItem("panevanta.presets.v1"));
 assert.equal(store.items[0].name,"Мой шаблон");
 assert.equal(store.defaults.video,store.items[0].id);
});
