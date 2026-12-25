import { useEffect } from "react";

export const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");

export function installTooltips() {
  const tooltip = document.createElement("div");
  tooltip.className = "pv-tooltip";
  tooltip.hidden = true;
  tooltip.setAttribute("aria-hidden", "true");
  document.body.append(tooltip);
  let target;
  let timer;

  function hide() {
    clearTimeout(timer);
    tooltip.hidden = true;
    target = null;
  }

  function show(event) {
    if (event.type === "focusin" && !event.target?.matches?.(":focus-visible")) return;
    const next = event.target instanceof Element && event.target.closest("[data-tooltip]");
    if (next === target) return;
    hide();
    if (!next || !next.dataset.tooltip || event.pointerType === "touch") return;
    target = next;
    timer = setTimeout(() => {
      if (!next.isConnected) return hide();
      const rect = next.getBoundingClientRect();
      tooltip.textContent = next.dataset.tooltip;
      tooltip.hidden = false;
      const width = tooltip.offsetWidth;
      const height = tooltip.offsetHeight;
      tooltip.style.left = `${Math.max(6, Math.min(rect.left + (rect.width - width) / 2, window.innerWidth - width - 6))}px`;
      tooltip.style.top = `${rect.bottom + height + 12 <= window.innerHeight ? rect.bottom + 7 : Math.max(6, rect.top - height - 7)}px`;
    }, 360);
  }

  document.addEventListener("pointerover", show, { passive: true });
  document.addEventListener("focusin", show);
  document.addEventListener("focusout", hide);
  document.addEventListener("visibilitychange", hide);
  document.addEventListener("keydown", event => {
    if (event.key === "Escape") hide();
  });
  document.addEventListener("pointerdown", hide);
  document.addEventListener("pointerout", (event) => {
    if (target && !target.contains(event.relatedTarget)) hide();
  }, { passive: true });
  document.addEventListener("scroll", hide, { capture: true, passive: true });
  document.documentElement.addEventListener("pointerleave", hide);
  window.addEventListener("blur", hide);
}

export function useGlass(enabled, selector = "[data-glass]") {
  useEffect(() => {
    if (!enabled || !window.matchMedia("(any-pointer: fine)").matches) return;
    let target = null;
    let pointer = null;
    let frame = 0;
    let rect = null;
    let hitTest = false;
    let spotX;
    let spotY;

    function clear() {
      if (target) {
        target.removeAttribute("data-lit");
        target = null;
      }
      pointer = null;
      hitTest = false;
      rect = null;
    }

    function paint() {
      if (!pointer) return;
      const { x, y } = pointer;
      if (hitTest) {
        hitTest = false;
        pointer.element = document.elementFromPoint(x, y)?.closest(selector);
      }
      const { element } = pointer;
      if (!element?.isConnected || element.matches(":disabled,[data-disabled]")) return clear();
      if (target !== element) {
        target?.removeAttribute("data-lit");
        target = element;
        rect = null;
        spotX = undefined;
        spotY = undefined;
      }
      rect ??= target.getBoundingClientRect();
      if (!rect.width || !rect.height) return;
      const nextX = Math.round(x - rect.left);
      const nextY = Math.round(y - rect.top);
      if (nextX !== spotX) {
        spotX = nextX;
        target.style.setProperty("--spot-x", `${spotX}px`);
      }
      if (nextY !== spotY) {
        spotY = nextY;
        target.style.setProperty("--spot-y", `${spotY}px`);
      }
      if (!target.hasAttribute("data-lit")) target.setAttribute("data-lit", "");
    }

    function track(event) {
      if (event.pointerType === "touch") return;
      const element = event.target instanceof Element && event.target.closest(selector);
      if (!element) { clear(); return; }
      if (rect && pointer?.element === element && pointer.x === event.clientX && pointer.y === event.clientY) return;
      pointer = { element, x: event.clientX, y: event.clientY };
      // WebView2 already coalesces mouse motion. Commit before the next paint.
      hitTest = false;
      paint();
    }

    function invalidate() {
      if (!pointer) return;
      hitTest = true;
      rect = null;
      if (!frame) frame = requestAnimationFrame(() => { frame = 0; paint(); });
    }

    function settled(event) {
      if (event.target !== target || !["scale", "translate", "transform"].includes(event.propertyName)) return;
      invalidate();
    }

    document.addEventListener("pointermove", track, { passive: true });
    document.addEventListener("transitionend", settled, { passive: true });
    document.addEventListener("visibilitychange", clear);
    document.addEventListener("pointercancel", clear);
    document.documentElement.addEventListener("pointerleave", clear);
    document.addEventListener("scroll", invalidate, { capture: true, passive: true });
    window.addEventListener("resize", invalidate);
    window.addEventListener("blur", clear);
    return () => {
      clear();
      cancelAnimationFrame(frame);
      document.removeEventListener("pointermove", track);
      document.removeEventListener("transitionend", settled);
      document.removeEventListener("visibilitychange", clear);
      document.removeEventListener("pointercancel", clear);
      document.documentElement.removeEventListener("pointerleave", clear);
      document.removeEventListener("scroll", invalidate, true);
      window.removeEventListener("resize", invalidate);
      window.removeEventListener("blur", clear);
    };
  }, [enabled, selector]);
}
