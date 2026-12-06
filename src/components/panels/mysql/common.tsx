import {
  type CSSProperties,
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import { familyList, type PanelFont } from "../../../lib/fonts";
import type { AppError } from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { useRegisterRefresh } from "../refresh";
import "./mysql.css";

/** The panel's font settings as CSS: sizes in mysql.css scale with --fs. */
export function panelStyle(font: PanelFont): CSSProperties {
  const list = familyList(font.family);
  return {
    "--fs": `${font.size}px`,
    ...(list ? { fontFamily: `${list}, var(--font-ui-base)` } : {}),
  } as CSSProperties;
}

/** Runs `load` on mount and whenever it changes; `reload` runs it again. A slow older call never overwrites a newer one. */
export function useLoad<T>(load: () => Promise<T>) {
  const [state, setState] = useState<{
    data: T | null;
    error: AppError | null;
    loading: boolean;
  }>({ data: null, error: null, loading: true });
  const latest = useRef(0);
  const reload = useCallback(async () => {
    const call = ++latest.current;
    setState((s) => ({ ...s, loading: true }));
    try {
      const data = await load();
      if (call === latest.current) {
        setState({ data, error: null, loading: false });
      }
    } catch (e) {
      if (call === latest.current) {
        setState((s) => ({ ...s, error: toAppError(e), loading: false }));
      }
    }
  }, [load]);
  useEffect(() => {
    void reload();
    return () => {
      latest.current++;
    };
  }, [reload]);
  useRegisterRefresh(reload);
  return { ...state, reload };
}

/** Calls `tick` every `ms` while `on`, never two at once. */
export function usePoll(tick: () => Promise<void>, ms: number, on: boolean) {
  const latest = useRef(tick);
  useEffect(() => {
    latest.current = tick;
  });
  useEffect(() => {
    if (!on) return;
    let busy = false;
    const timer = setInterval(async () => {
      if (busy) return;
      busy = true;
      try {
        await latest.current();
      } finally {
        busy = false;
      }
    }, ms);
    return () => clearInterval(timer);
  }, [on, ms]);
}

/** Calls `fn` when the tab is shown again (not on the first render). */
export function useOnShow(active: boolean, fn: () => void) {
  const was = useRef(active);
  useEffect(() => {
    if (active && !was.current) fn();
    was.current = active;
  }, [active, fn]);
}

/** A labelled value in a card grid. */
export function Card({
  label,
  children,
  sub,
}: {
  label: string;
  children: ReactNode;
  sub?: ReactNode;
}) {
  return (
    <div className="my-card">
      <div className="my-card-label">{label}</div>
      <div className="my-card-value">{children}</div>
      {sub !== undefined && <div className="my-card-sub">{sub}</div>}
    </div>
  );
}

/** A search box with its own state-free API: the parent owns the text. */
export function SearchBox({
  value,
  onChange,
  label,
}: {
  value: string;
  onChange: (text: string) => void;
  label: string;
}) {
  return (
    <input
      type="text"
      className="my-search"
      placeholder={label}
      aria-label={label}
      value={value}
      spellCheck={false}
      onChange={(e) => onChange(e.target.value)}
    />
  );
}

/** A checkbox in a toolbar. */
export function Toggle({
  checked,
  onChange,
  children,
}: {
  checked: boolean;
  onChange: (on: boolean) => void;
  children: ReactNode;
}) {
  return (
    <label className="my-toggle">
      <input
        type="checkbox"
        checked={checked}
        onChange={(e) => onChange(e.target.checked)}
      />
      {children}
    </label>
  );
}
