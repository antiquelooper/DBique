import { useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { useT } from "../lib/i18n";
import { Icon, IconButton } from "./Icon";

export interface Notice {
  id: number;
  /** busy: still working; ok/error: finished. */
  tone: "busy" | "ok" | "error";
  text: string;
  /** A button after the text, e.g. "Install and restart". */
  action?: { label: string; onClick: () => void };
}

// Where notices go: the AI panel's dock while that panel is shown (it sets this), else the corner.
let dock: HTMLElement | null = null;
const docks = new Set<() => void>();
export function setNoticeDock(el: HTMLElement | null) {
  dock = el;
  for (const listener of docks) listener();
}
const subscribeDock = (listener: () => void) => {
  docks.add(listener);
  return () => {
    docks.delete(listener);
  };
};

/**
 * Non-blocking messages: results of work that outlives the click (dump, restore). One list, like
 * the checks under a pull request; a header with "Clear all" appears once there are two or more.
 */
export function Notices({
  notices,
  onDismiss,
  onClear,
  docked,
}: {
  notices: Notice[];
  onDismiss: (id: number) => void;
  onClear: () => void;
  /** The AI panel's shell is on screen (not behind Settings or Help): use its dock when it has one. */
  docked: boolean;
}) {
  const t = useT();
  const dockEl = useSyncExternalStore(subscribeDock, () => dock);
  const target = docked ? dockEl : null;
  if (notices.length === 0) return null;
  const box = (
    <div className={target ? "notices docked" : "notices"}>
      {notices.length > 1 && (
        <div className="notices-head">
          <span>{t("shell.notices", { n: notices.length })}</span>
          <button type="button" className="notices-clear" onClick={onClear}>
            {t("shell.noticesClear")}
          </button>
        </div>
      )}
      {notices.map((n) => (
        <div
          key={n.id}
          className={`notice ${n.tone}`}
          role={n.tone === "error" ? "alert" : "status"}
        >
          {n.tone === "busy" ? (
            <span className="notice-spin" aria-hidden="true" />
          ) : (
            <Icon name={n.tone === "ok" ? "done" : "failed"} />
          )}
          <span className="notice-text">{n.text}</span>
          {n.action && (
            <button
              type="button"
              className="btn compact"
              onClick={n.action.onClick}
            >
              {n.action.label}
            </button>
          )}
          <IconButton
            icon="close"
            label={t("common.dismiss")}
            onClick={() => onDismiss(n.id)}
          />
        </div>
      ))}
    </div>
  );
  return target ? createPortal(box, target) : box;
}
