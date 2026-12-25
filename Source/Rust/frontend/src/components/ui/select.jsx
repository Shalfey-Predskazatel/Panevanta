import React from "react";
import * as SelectPrimitive from "@radix-ui/react-select";
import { Check, ChevronDown, ChevronUp } from "lucide-react";
import { playUi, slot } from "../../lib/feedback";

export function Select({ id, value, onValueChange, disabled, placeholder, children }) {
  const changed = React.useRef(false);
  const trigger = React.useRef(null);
  const signature = slot(id);
  function openChange(open) {
    if (open) changed.current = false;
    if (!changed.current) playUi(open ? "menuOpen" : "menuClose", signature);
  }
  function select(next) {
    changed.current = true;
    onValueChange(next);
    const label = trigger.current?.firstElementChild;
    if (!label?.animate || document.documentElement.dataset.effects !== "on"
        || window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    label.animate([
      { opacity: .6, translate: `${signature % 2 ? -3 : 3}px 1px` },
      { opacity: 1, translate: "none" },
    ], { duration: 135 + signature * 2, easing: "ease-out" });
  }
  return (
    <SelectPrimitive.Root value={String(value)} onOpenChange={openChange} onValueChange={select} disabled={disabled}>
      <SelectPrimitive.Trigger ref={trigger} id={id} data-glass className="pv-select">
        <SelectPrimitive.Value placeholder={placeholder} />
        <SelectPrimitive.Icon asChild><ChevronDown size={15} aria-hidden="true" /></SelectPrimitive.Icon>
      </SelectPrimitive.Trigger>
      <SelectPrimitive.Portal>
        <SelectPrimitive.Content data-menu={id} className="pv-select-menu" position="popper" sideOffset={5} collisionPadding={10}>
          <SelectPrimitive.ScrollUpButton className="pv-select-scroll"><ChevronUp size={14} /></SelectPrimitive.ScrollUpButton>
          <SelectPrimitive.Viewport className="pv-select-viewport">{children}</SelectPrimitive.Viewport>
          <SelectPrimitive.ScrollDownButton className="pv-select-scroll"><ChevronDown size={14} /></SelectPrimitive.ScrollDownButton>
        </SelectPrimitive.Content>
      </SelectPrimitive.Portal>
    </SelectPrimitive.Root>
  );
}

export function SelectGroup({ label, children }) {
  return <SelectPrimitive.Group><SelectPrimitive.Label className="pv-select-label">{label}</SelectPrimitive.Label>{children}</SelectPrimitive.Group>;
}

export function SelectItem({ value, children }) {
  return (
    <SelectPrimitive.Item className="pv-select-item" data-glass value={String(value)}>
      <SelectPrimitive.ItemText>{children}</SelectPrimitive.ItemText>
      <SelectPrimitive.ItemIndicator className="pv-select-check"><Check size={15} aria-hidden="true" /></SelectPrimitive.ItemIndicator>
    </SelectPrimitive.Item>
  );
}
