import {
  type KeyboardEvent,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import { api } from "../../lib/api";
import type { Host } from "../../lib/host";
import { locale, t, useT } from "../../lib/i18n";
import type { Connection, ResultFormat } from "../../lib/types";
import { formatBytes, formatMs } from "../../lib/util";
import { ContextMenu, type MenuEntry } from "../ContextMenu";
import { Icon, IconButton } from "../Icon";

/** What a result needs to export the statement that produced it. */
export interface ExportSource {
  conn: Connection;
  db?: string;
  /** PostgreSQL: the schema that went first in `search_path` when the statement ran. */
  schema?: string | null;
  /** SQLite: the id of the tab whose kept session the export runs on, so it reads what that holds. */
  keep?: string | null;
  /** SQLite: that tab used its session before, so finding it gone is a loss. */
  resumed?: boolean;
  /** The statement (MySQL, PostgreSQL, SQLite) or command (MongoDB) that ran. */
  query: string;
  host: Host;
}

const FORMATS: [
  ResultFormat,
  "results.exportCsv" | "results.exportJson" | "results.exportXlsx",
][] = [
  ["csv", "results.exportCsv"],
  ["json", "results.exportJson"],
  ["xlsx", "results.exportXlsx"],
];

/** Runs the statement again on the backend and streams every row to a file the user picks. */
async function exportResult(
  { conn, db, schema, query, host, keep, resumed }: ExportSource,
  format: ResultFormat,
) {
  const mongo = conn.kind === "mongodb";
  // The export runs the statement again; the backend refuses a writing one too, in English,
  // so the user is told here first, before a file is asked for.
  if (
    (conn.kind === "postgres" || conn.kind === "sqlite") &&
    (await api.classifyWrite(conn.kind, query).catch(() => false))
  ) {
    host.notify(t("pgtransfer.exportReadOnly"), "error");
    return;
  }
  const requestId = crypto.randomUUID();
  await host.background(
    t("results.exportBusy"),
    t("results.exportFailed"),
    async () => {
      const r = mongo
        ? await api.mongoExportQuery(
            conn.id,
            requestId,
            db ?? "",
            query,
            format,
          )
        : conn.kind === "postgres"
          ? await api.postgresExportQuery(
              conn.id,
              requestId,
              db ?? null,
              schema ?? null,
              query,
              format,
            )
          : conn.kind === "sqlite"
            ? await api.sqliteExportQuery(conn.id, requestId, query, format, {
                schema: null,
                keep: keep ?? null,
                resumed: resumed === true,
              })
            : await api.mysqlExportQuery(
                conn.id,
                requestId,
                db ?? null,
                query,
                format,
                {
                  schema: null,
                  keep: keep ?? null,
                  resumed: resumed === true,
                },
              );
      if (!r) return null;
      const text = t(r.capped ? "results.exportedCapped" : "results.exported", {
        count: r.rows.toLocaleString(locale()),
        unit: t(mongo ? "results.unitDocs" : "results.unitRows"),
        size: formatBytes(r.bytes),
        time: formatMs(r.elapsedMs),
        path: r.path,
      });
      return r.clippedCells > 0
        ? `${text} ${t("results.exportClipped", { cells: r.clippedCells.toLocaleString(locale()) })}`
        : text;
    },
    () => api.cancelQuery(conn.id, requestId),
  );
}

/** `Export`: CSV, JSON or Excel of the whole result. */
export function ExportButton({ source }: { source: ExportSource }) {
  const t = useT();
  const [at, setAt] = useState<{ x: number; y: number } | null>(null);
  const close = useCallback(() => setAt(null), []);
  const items: MenuEntry[] = FORMATS.map(([format, label]) => ({
    label: t(label),
    onSelect: () => void exportResult(source, format),
  }));
  return (
    <>
      <button
        type="button"
        className="btn compact ghost"
        title={t("results.exportTitle")}
        aria-haspopup="menu"
        aria-expanded={at !== null}
        onClick={(e) => {
          const box = e.currentTarget.getBoundingClientRect();
          setAt({ x: box.left, y: box.bottom });
        }}
      >
        {t("results.export")}
        <Icon name="down" />
      </button>
      {at && <ContextMenu x={at.x} y={at.y} items={items} onClose={close} />}
    </>
  );
}

/**
 * The small search bar over a result. The view owns the matches; this shows the
 * query, `3 of 17`, and steps: Enter next, Shift+Enter previous, Esc closes. `focusTick` changes
 * when the find shortcut is pressed again, to put the cursor back in the field.
 */
export function FindBar({
  query,
  onQuery,
  matches,
  current,
  onStep,
  onClose,
  placeholder,
  focusTick,
}: {
  query: string;
  onQuery: (query: string) => void;
  matches: number;
  /** Zero-based position of the current match. */
  current: number;
  onStep: (by: 1 | -1) => void;
  onClose: () => void;
  placeholder: string;
  focusTick: number;
}) {
  const t = useT();
  const input = useRef<HTMLInputElement>(null);
  // biome-ignore lint/correctness/useExhaustiveDependencies: focusTick only re-triggers the focus.
  useEffect(() => {
    input.current?.focus();
    input.current?.select();
  }, [focusTick]);
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    // Enter that ends an IME composition is the IME's.
    if (e.nativeEvent.isComposing) return;
    if (e.key === "Enter") onStep(e.shiftKey ? -1 : 1);
    else if (e.key === "Escape") onClose();
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
  return (
    <search className="find-bar">
      <Icon name="search" />
      <input
        ref={input}
        type="text"
        value={query}
        placeholder={placeholder}
        aria-label={placeholder}
        spellCheck={false}
        onChange={(e) => onQuery(e.target.value)}
        onKeyDown={onKeyDown}
      />
      <span className="find-count" aria-live="polite">
        {query &&
          (matches > 0
            ? t("results.findCount", { index: current + 1, total: matches })
            : t("results.findNone"))}
      </span>
      <IconButton
        icon="up"
        label={t("results.findPrev")}
        disabled={matches === 0}
        onClick={() => onStep(-1)}
      />
      <IconButton
        icon="down"
        label={t("results.findNext")}
        disabled={matches === 0}
        onClick={() => onStep(1)}
      />
      <IconButton
        icon="close"
        label={t("results.findClose")}
        onClick={onClose}
      />
    </search>
  );
}

/** The next of `count` matches after stepping `by` from `from`, wrapping around. */
export const stepIndex = (from: number, by: 1 | -1, count: number) =>
  count === 0 ? 0 : (((from + by) % count) + count) % count;
