import {
  type KeyboardEvent,
  type PointerEvent,
  useEffect,
  useState,
} from "react";
import { useT } from "../lib/i18n";

const KEY_STEP = 16;

/** A number or flag kept in localStorage under `dbique.<key>`; anything unreadable falls back. */
export function useStored<T extends number | boolean>(
  key: string,
  fallback: T,
) {
  const name = `dbique.${key}`;
  const [value, setValue] = useState<T>(() => {
    try {
      const stored: unknown = JSON.parse(localStorage.getItem(name) ?? "null");
      return typeof stored === typeof fallback ? (stored as T) : fallback;
    } catch {
      return fallback;
    }
  });
  useEffect(() => {
    localStorage.setItem(name, JSON.stringify(value));
  }, [name, value]);
  return [value, setValue] as const;
}

export interface SplitSize {
  initial: number;
  min: number;
  max: number;
}

/**
 * Focusable drag handle that resizes the pane on one side of it (WAI-ARIA window splitter):
 * drag or arrow keys resize, double-click resets. `pane` says which sibling it sizes.
 */
export function Splitter({
  label,
  orientation,
  pane,
  size,
  initial,
  min,
  max,
  onResize,
}: SplitSize & {
  label: string;
  /** "vertical": a vertical bar between side-by-side panes. */
  orientation: "vertical" | "horizontal";
  pane: "before" | "after";
  size: number;
  onResize: (size: number) => void;
}) {
  const t = useT();
  const vertical = orientation === "vertical";
  // Moving toward the sized pane shrinks it.
  const sign = pane === "before" ? 1 : -1;
  const clamp = (n: number) => Math.round(Math.min(max, Math.max(min, n)));
  // Flex limits can render the pane smaller than `size` in a small window; start from what is shown.
  const shown = (bar: HTMLElement) => {
    const el =
      pane === "before" ? bar.previousElementSibling : bar.nextElementSibling;
    const rect = el?.getBoundingClientRect();
    return rect ? (vertical ? rect.width : rect.height) : size;
  };

  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    // Keeps the drag from selecting text.
    e.preventDefault();
    const bar = e.currentTarget;
    const start = vertical ? e.clientX : e.clientY;
    const from = shown(bar);
    const move = (ev: globalThis.PointerEvent) =>
      onResize(
        clamp(from + sign * ((vertical ? ev.clientX : ev.clientY) - start)),
      );
    const end = () => {
      bar.removeEventListener("pointermove", move);
      bar.removeEventListener("lostpointercapture", end);
      delete bar.dataset.dragging;
    };
    bar.setPointerCapture(e.pointerId);
    bar.dataset.dragging = "";
    bar.addEventListener("pointermove", move);
    bar.addEventListener("lostpointercapture", end);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const [less, more] = vertical
      ? ["ArrowLeft", "ArrowRight"]
      : ["ArrowUp", "ArrowDown"];
    if (e.key !== less && e.key !== more) return;
    e.preventDefault();
    const step = (e.key === more ? KEY_STEP : -KEY_STEP) * sign;
    onResize(clamp(shown(e.currentTarget) + step));
  };

  return (
    // biome-ignore lint/a11y/useSemanticElements: an <hr> cannot take focus or pointer drags.
    <div
      className={`splitter ${orientation}`}
      role="separator"
      tabIndex={0}
      title={t("shell.splitterTip")}
      aria-label={label}
      aria-orientation={orientation}
      aria-valuenow={size}
      aria-valuemin={min}
      aria-valuemax={max}
      onPointerDown={onPointerDown}
      onKeyDown={onKeyDown}
      onDoubleClick={() => onResize(initial)}
    />
  );
}
