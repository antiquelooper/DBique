import {
  type CSSProperties,
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import { familyList, type PanelFont } from "../../../lib/fonts";
import type { Host } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import type { AppError } from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { useRegisterRefresh } from "../refresh";
import { fmtNumber } from "./format";
import "./mysql.css";

/** The panel's font settings as CSS: sizes in mysql.css scale with --fs. */
export function panelStyle(font: PanelFont): CSSProperties {
  const list = familyList(font.family);
  return {
    "--fs": `${font.size}px`,
    ...(list ? { fontFamily: `${list}, var(--font-ui-base)` } : {}),
  } as CSSProperties;
}

/**
 * Runs `load` on mount and whenever it changes; `reload` runs it again. A slow older call never
 * overwrites a newer one. `poll`, for a monitoring panel: also reloads when its tab is shown again,
 * and every `ms` while it is shown (`null`: not), never two loads at once.
 */
export function useLoad<T>(
  load: () => Promise<T>,
  poll?: { active: boolean; ms: number | null },
) {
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
  const active = poll?.active ?? false;
  const ms = active ? (poll?.ms ?? null) : null;
  const wasActive = useRef(active);
  useEffect(() => {
    if (active && !wasActive.current) void reload();
    wasActive.current = active;
  }, [active, reload]);
  useEffect(() => {
    if (ms === null) return;
    let busy = false;
    const timer = setInterval(async () => {
      if (busy) return;
      busy = true;
      try {
        await reload();
      } finally {
        busy = false;
      }
    }, ms);
    return () => clearInterval(timer);
  }, [ms, reload]);
  return { ...state, reload };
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

/** The exact row count next to the estimate: a full scan, so only on request. A reload of `data` drops it. */
export function ExactCount({
  data,
  count,
  host,
}: {
  data: unknown;
  /** Null when there is nothing to count yet. */
  count: (() => Promise<number>) | null;
  host: Host;
}) {
  const t = useT();
  const [exact, setExact] = useState<{ of: unknown; rows: number } | null>(
    null,
  );
  const [busy, setBusy] = useState(false);
  const run = async () => {
    if (!count) return;
    setBusy(true);
    try {
      setExact({ of: data, rows: await count() });
    } catch (e) {
      host.notify(
        t("menus.countFailed", { error: toAppError(e).message }),
        "error",
      );
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <button
        type="button"
        className="btn compact ghost"
        title={t("menus.countRowsTitle")}
        disabled={busy}
        onClick={run}
      >
        {busy ? t("menus.countingRows") : t("menus.countRows")}
      </button>
      {exact && exact.of === data && <strong> {fmtNumber(exact.rows)}</strong>}
    </>
  );
}
