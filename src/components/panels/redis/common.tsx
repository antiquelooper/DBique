import { type CSSProperties, type ReactNode, useEffect, useRef } from "react";
import { familyList, type PanelFont } from "../../../lib/fonts";
import { useRegisterRefresh } from "../refresh";
import "./redis-panels.css";

/** The panel root: the Results font setting applies, like the key view. */
export function PanelRoot({
  font,
  children,
}: {
  font: PanelFont;
  children: ReactNode;
}) {
  const list = familyList(font.family);
  const style: Record<string, string> = { "--fs": `${font.size}px` };
  if (list) {
    // Fallbacks keep a missing font from dropping to the browser's serif default.
    style["--font-ui"] = `${list}, var(--font-ui-base)`;
    style["--font-mono"] = `${list}, var(--font-mono-base)`;
  }
  return (
    <div className="rp" style={style as CSSProperties}>
      {children}
    </div>
  );
}

/**
 * Runs `load` now and then every `ms` (never overlapping itself) while the tab is shown;
 * hidden tabs and `ms === null` do not poll. `load` handles its own errors.
 */
export function usePoll(
  active: boolean,
  ms: number | null,
  load: () => Promise<void>,
) {
  const latest = useRef(load);
  useEffect(() => {
    latest.current = load;
  });
  useRegisterRefresh(load);
  useEffect(() => {
    if (!active) return;
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const tick = async () => {
      await latest.current();
      if (live && ms !== null) timer = setTimeout(tick, ms);
    };
    tick();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [active, ms]);
}

/** A scroll box that follows new content until the user scrolls up. */
export function useFollow<T extends HTMLElement>(changed: unknown) {
  const ref = useRef<T>(null);
  const stuck = useRef(true);
  // biome-ignore lint/correctness/useExhaustiveDependencies: `changed` is the trigger.
  useEffect(() => {
    const el = ref.current;
    if (el && stuck.current) el.scrollTop = el.scrollHeight;
  }, [changed]);
  const onScroll = () => {
    const el = ref.current;
    if (el)
      stuck.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
  };
  return { ref, onScroll };
}

/** 15 -> "15 µs", 2500 -> "2.5 ms". */
export function formatMicros(us: number): string {
  if (us < 1000) return `${us} µs`;
  if (us < 1_000_000) return `${(us / 1000).toFixed(1)} ms`;
  return `${(us / 1_000_000).toFixed(2)} s`;
}

/** "14:03:22.087" in local time, whatever the locale. */
export function clock(ms: number): string {
  const d = new Date(ms);
  const two = (n: number) => String(n).padStart(2, "0");
  return `${two(d.getHours())}:${two(d.getMinutes())}:${two(d.getSeconds())}.${String(d.getMilliseconds()).padStart(3, "0")}`;
}
