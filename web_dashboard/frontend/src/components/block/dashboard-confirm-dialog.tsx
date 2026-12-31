/*! ObsidianUI · Copyright (c) 2026 ObsidianUI · /licenses/obsidian-ui.txt */
"use client";

import { showDialog } from "@/components/ui/dialog";
import { AlertTriangle, Info } from "lucide-react";
import type { ReactNode } from "react";
import { Button } from "@/components/motion/button/base";

export type DashboardConfirmDialogProps = {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: ReactNode;
  description?: ReactNode;
  confirmLabel?: ReactNode;
  cancelLabel?: ReactNode;
  /** "danger" paints the confirm button red, for deleting and other actions that remove things. */
  tone?: "default" | "danger";
  onConfirm: () => void;
};

export function DashboardConfirmDialog({
  open,
  onOpenChange,
  title,
  description,
  confirmLabel = "Confirm",
  cancelLabel = "Cancel",
  tone = "default",
  onConfirm,
}: DashboardConfirmDialogProps) {
  const Icon = tone === "danger" ? AlertTriangle : Info;
  if (!open) return null;

  function dismiss() {
    onOpenChange(false);
  }

  return (
    <dialog ref={showDialog} role="alertdialog" className="dialog-card m-auto"
      aria-labelledby="confirm-title" aria-describedby="confirm-description" onCancel={dismiss}>
      <div className="dialog-body">
        <Icon aria-hidden="true" className={tone === "danger" ? "dialog-icon is-defect" : "dialog-icon"} />
        <h2 id="confirm-title">{title}</h2>
        <p id="confirm-description" className={description ? undefined : "sr-only"}>{description ?? title}</p>
      </div>
      <div className="dialog-actions">
        <Button variant="secondary" onClick={dismiss}>{cancelLabel}</Button>
        <Button variant={tone === "danger" ? "danger" : "primary"} onClick={() => { dismiss(); onConfirm(); }}>
          {confirmLabel}
        </Button>
      </div>
    </dialog>
  );
}

export default DashboardConfirmDialog;
