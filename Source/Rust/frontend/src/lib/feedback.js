import { invoke } from "@tauri-apps/api/core";

// Fixed slots keep pitch and motion independent of label text, rendering order,
// transient window handles and which other features happen to be enabled.
export const controlNames = [
  "source", "input", "height", "multiplier", "quality", "scale", "peak-mode",
  "nr-resolution", "nr-passes", "theme", "tune-goal", "quick-height",
  "quick-nr-resolution", "quick-nr-style", "peak-nits", "nr-tone", "nr-structure",
  "nr-skin", "style-a", "style-b", "style-c", "nr-mask", "nr-ui", "nr-detail",
  "quick-detail", "streamer", "metrics", "sound", "motion", "theme-cycle",
  "pref-sound", "pref-motion", "pin", "settings", "close-settings", "close-tune",
  "mini", "minimize", "maximize", "to-tray", "refresh", "hotkey", "journal",
  "vfg", "sr", "hdr", "nr", "quick-vfg", "quick-sr", "quick-hdr", "quick-nr",
  "tray-vfg", "tray-sr", "tray-hdr", "tray-nr", "tune-vfg", "tune-sr", "tune-hdr",
  "tune-nr", "tune", "tune-start", "tune-cancel", "tune-retry", "tune-apply",
  "tune-details", "start", "stop", "stream", "quick-start", "quick-stop",
  "expand", "fold", "full", "hide", "drag", "tray-start", "tray-stop",
  "tray-close", "tray-mini", "tray-settings", "tray-main", "tray-exit",
  "estimate-gpu","export-measure","export","close-export","export-source","export-folder","export-run","export-cancel","export-show",
  "export-fps","export-format","export-height","export-preset","export-quality","export-container",
  "export-fx-quality","export-fx-peak","export-fx-nrStyle","export-fx-nrResolution","export-fx-nrPasses",
  "export-sr","export-hdr","export-nr","export-nrDetail","export-nrAutoMask","export-nrUiCorrection",
  "file-nrTone","file-nrStructure","file-nrSkin","palette","boosty",
];
const slots = new Map(controlNames.map((key, i) => [key, i + 1]));
export function slot(name) { return slots.get(name) || 0; }

// Fixed-size pickers have disjoint ranges. Reserve the rest of the byte
// for the dynamic list of sources, without retaining window names or IDs.
const menus = [
  ["input", 15], ["height", 4], ["multiplier", 7], ["quality", 3], ["scale", 4],
  ["peak-mode", 2], ["nr-resolution", 7], ["nr-passes", 3], ["theme", 3],
  ["tune-goal", 12], ["quick-height", 4], ["quick-nr-resolution", 7], ["quick-nr-style", 3],
];
let sourceOffset = 128;
const menuOffsets = new Map(menus.map(([name, length]) => {
  const offset = sourceOffset;
  sourceOffset += length;
  return [name, offset];
}));
export function optionSlot(name, index) {
  const start = menuOffsets.get(name) ?? sourceOffset;
  return start + Math.max(0, index) % (256 - start);
}

export function playUi(cue, variant = 0) {
  if (document.documentElement.dataset.sound !== "on" || !("__TAURI_INTERNALS__" in window)) return;
  invoke("feedback", { cue, variant }).catch(() => {});
}

export function controlSlot(control) {
  if (control.matches('[role="option"]')) {
    const menu = control.closest("[data-menu]");
    if (!menu) return 0;
    const index = Array.prototype.indexOf.call(menu.querySelectorAll('[role="option"]'), control);
    return optionSlot(menu.dataset.menu, index);
  }
  const { dataset } = control;
  const effect = dataset.effectMotion;
  if (effect) {
    const prefix = control.closest(".pv-tray-effect") ? "tray-" : control.closest(".pv-compact-effect") ? "quick-" : "";
    return slot(prefix + effect);
  }
  return slot(dataset.actionMotion || control.id);
}

export function hoverMotion(id) {
  const name = controlNames[id - 1];
  let move;
  if (name==="palette") {
    move={rotate:"-14deg",scale:"1.11"};
  } else if (name?.startsWith("export") || name?.startsWith("file-") || name==="close-export") {
    move={scale:"1.09",translate:"0 -1px"};
  } else if (name?.startsWith("style-")) {
    move = name === "style-b" ? { translate: "0 -1px", scale: "1.12" }
      : { rotate: name === "style-a" ? "-8deg" : "8deg", scale: "1.13" };
  } else if (["theme-cycle", "refresh", "motion", "settings", "expand", "fold"].includes(name)) {
    move = { rotate: (name === "refresh" ? 38 : name === "fold" ? -20 : 16) + "deg" };
  } else if (["start", "quick-start", "stream", "tray-start", "tray-mini", "tray-settings", "tray-main"].includes(name)) {
    move = { translate: "2px 0" };
  } else if (["minimize", "hide", "to-tray", "mini"].includes(name)) {
    move = { translate: "0 2px", scale: ".94" };
  } else if (["tray-exit", "tray-close", "close-settings", "close-tune"].includes(name)) {
    move = { rotate: "12deg" };
  } else if (name?.includes("vfg") || name === "hotkey") {
    move = { scale: "1.09 .94" };
  } else if (name?.includes("nr") || name?.includes("sound")) {
    move = { rotate: "-8deg", scale: "1.08" };
  } else if (id >= 1 && id <= 14) {
    move = { translate: "0 2px" };
  } else {
    move = { scale: "1.105" };
  }
  return { move, duration: 164 + (id * 19) % 83 };
}

const pulses = new WeakMap();
function respond(control, id) {
  if (document.documentElement.dataset.effects !== "on" || !id || id >= 128) return;
  const target = control.querySelector("svg, .pv-switch-thumb, kbd") ||
    (control.type === "radio" && control.nextElementSibling?.firstElementChild);
  if (!target?.animate) return;
  const { move, duration } = hoverMotion(id);
  pulses.get(target)?.cancel();
  // Individual properties compose with the real switch translation and the
  // reserved button box. The transform matrix of either is left untouched.
  pulses.set(target, target.animate([{}, { ...move, offset: .46 }, {}],
    { duration, easing: "cubic-bezier(.22,.65,.28,1)" }));
}

export function observeControls({ sound, motion }) {
  const root = document.documentElement;
  root.dataset.sound = sound ? "on" : "off";
  if (!sound && !motion) return;
  let previous = -Infinity;
  function enter(event) {
    if (event.pointerType !== "mouse" || !(event.target instanceof Element)) return;
    const hit = event.target.closest("button, [role=option], summary, input, label, .pv-compact-handle");
    if (!hit) return;
    const control = hit instanceof HTMLLabelElement ? hit.control : hit;
    if (!control || control.matches(":disabled, [aria-disabled=true], [data-disabled]")) return;
    const region = control.labels?.[0]?.contains(control) ? control.labels[0] : control;
    if (event.relatedTarget instanceof Node && region.contains(event.relatedTarget)) return;
    const id = controlSlot(control);
    if (motion) respond(control, id);
    if (!sound || !id) return;
    const now = performance.now();
    if (now - previous < 112) return;
    previous = now;
    playUi("hover", id);
  }
  document.addEventListener("pointerover", enter, { passive: true });
  return () => {
    root.dataset.sound = "off";
    document.removeEventListener("pointerover", enter);
  };
}
