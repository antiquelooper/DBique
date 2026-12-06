import {
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import { t, useT } from "../../../lib/i18n";
import type { AppError } from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { Icon } from "../../Icon";
import { useRegisterRefresh } from "../refresh";
import "./mongo.css";

/** What `useLoad` hands a panel. */
export interface Loaded<T> {
  data: T | null;
  error: AppError | null;
  loading: boolean;
  reload: () => Promise<void>;
}

/**
 * Loads on mount and whenever `load` changes, while the tab is shown. `everyMs` polls; polling
 * stops with the tab and never overlaps a request still in flight. A reply that arrives after a
 * newer request started is dropped.
 */
export function useLoad<T>(
  load: () => Promise<T>,
  active: boolean,
  everyMs: number | null,
): Loaded<T> {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [loading, setLoading] = useState(false);
  const latest = useRef(0);
  const running = useRef(0);

  const reload = useCallback(async () => {
    const mine = ++latest.current;
    running.current++;
    setLoading(true);
    try {
      const next = await load();
      if (mine === latest.current) {
        setData(next);
        setError(null);
      }
    } catch (e) {
      if (mine === latest.current) setError(toAppError(e));
    } finally {
      running.current--;
      if (running.current === 0) setLoading(false);
    }
  }, [load]);

  useEffect(() => {
    if (!active) return;
    reload();
    if (!everyMs) return;
    const timer = setInterval(() => {
      if (running.current === 0) reload();
    }, everyMs);
    return () => clearInterval(timer);
  }, [active, everyMs, reload]);
  useRegisterRefresh(reload);

  return { data, error, loading, reload };
}

/** Panel header: a title, the panel's own controls, and Refresh. */
export function PanelBar({
  title,
  loading,
  onRefresh,
  children,
}: {
  title: string;
  loading: boolean;
  onRefresh: () => void;
  children?: ReactNode;
}) {
  const t = useT();
  return (
    <div className="mp-bar">
      <span className="mp-title">{title}</span>
      {loading && <span className="muted">{t("common.loading")}</span>}
      <span className="spacer" />
      {children}
      <button type="button" className="btn compact" onClick={onRefresh}>
        <Icon name="refresh" />
        {t("common.refresh")}
      </button>
    </div>
  );
}

/** A titled card of label/value rows. `level` tints it when the numbers inside need attention. */
export function Card({
  title,
  note,
  rows,
  level,
  hint,
  children,
}: {
  title: string;
  /** Muted text beside the title, e.g. what a rate was averaged over. */
  note?: string;
  rows: [string, ReactNode][];
  level?: "warn" | "danger";
  /** Tooltip of the card: why it is tinted. */
  hint?: string;
  /** Below the rows: a bar, a sparkline. */
  children?: ReactNode;
}) {
  return (
    <section
      className={`mp-card${level ? ` is-${level}` : ""}`}
      title={level ? hint : undefined}
    >
      <h3>
        {title}
        {note && <span className="mp-card-note">{note}</span>}
      </h3>
      <dl className="mp-kv">
        {rows.map(([label, value]) => (
          <div key={label} style={{ display: "contents" }}>
            <dt>{label}</dt>
            <dd>{value}</dd>
          </div>
        ))}
      </dl>
      {children}
    </section>
  );
}

/** A titled block of a panel that has several (Collection info). */
export function Section({
  title,
  loading,
  actions,
  children,
}: {
  title: string;
  loading?: boolean;
  actions?: ReactNode;
  children: ReactNode;
}) {
  const t = useT();
  return (
    <section className="mp-section">
      <h3>
        {title}
        {loading && <span className="muted">{t("common.loading")}</span>}
        <span className="spacer" />
        {actions}
      </h3>
      {children}
    </section>
  );
}

/** A horizontal fill, `percent` of 100 (clamped). */
export function Bar({ percent }: { percent: number }) {
  return (
    <div className="mp-bar-fill" aria-hidden="true">
      <span style={{ width: `${Math.min(100, Math.max(0, percent))}%` }} />
    </div>
  );
}

/** 93784 -> "1d 2h 3m". */
export function formatUptime(secs: number): string {
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const u = (unit: "d" | "h" | "m" | "s", n: number) =>
    t(`panels.unit.${unit}`, { n });
  if (d > 0) return `${u("d", d)} ${u("h", h)} ${u("m", m)}`;
  if (h > 0) return `${u("h", h)} ${u("m", m)}`;
  return m > 0 ? `${u("m", m)} ${u("s", secs % 60)}` : u("s", secs);
}
