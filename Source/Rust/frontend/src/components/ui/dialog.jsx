import React from "react";
import * as DialogPrimitive from "@radix-ui/react-dialog";
import { X } from "lucide-react";
import { Button } from "./button";

export const Dialog = DialogPrimitive.Root;
export const DialogTrigger = DialogPrimitive.Trigger;

export function DialogContent({ title, description, children, mode = "settings" }) {
  return (
    <DialogPrimitive.Portal>
      <DialogPrimitive.Overlay className="pv-dialog-scrim" />
      <DialogPrimitive.Content className="pv-dialog" data-mode={mode} data-glass>
        <div className="pv-dialog-head">
          <div><DialogPrimitive.Title>{title}</DialogPrimitive.Title><DialogPrimitive.Description>{description}</DialogPrimitive.Description></div>
          <DialogPrimitive.Close asChild><Button data-action-motion={`close-${mode}`} size="icon" variant="ghost" aria-label={mode==="export"?"Закрыть экспорт":"Закрыть настройки"} data-tooltip={mode==="export"?"Закрыть экспорт":"Закрыть настройки"}><X size={18} /></Button></DialogPrimitive.Close>
        </div>
        {children}
      </DialogPrimitive.Content>
    </DialogPrimitive.Portal>
  );
}
