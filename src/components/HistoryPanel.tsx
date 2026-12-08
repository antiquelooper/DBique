import { useCallback, useEffect, useMemo, useState } from "react";
import { api } from "../lib/api";
import {
  clearHistory,
  databasesOf,
  filterEntries,
  formatDuration,
  groupByDay,
  oneLine,
  onHistoryRecorded,
  recordsHistory,
} from "../lib/history";
import type { Host } from "../lib/host";
import { locale, useT } from "../lib/i18n";
import type { Connection, HistoryEntry } from "../lib/types";
import { toAppError } from "../lib/util";
import { Icon, IconButton } from "./Icon";
import { rowsText } from "./results/RunResults";
import { type SplitSize, Splitter } from "./Splitter";

/** The history panel's width limits; the app stores the chosen width. */
export const HISTORY_PANEL: SplitSize = { initial: 320, min: 240, max: 700 };

/** The panel with its splitter, beside a query tab's main column (query editor or Redis CLI). */
export function HistorySide({
  conn,
  width,
  onWidth,
  host,
  onInsert,
  onClose,
}: {
  conn: Connection;
  width: number;
  onWidth: (width: number) => void;
  host: Host;
  onInsert: (statement: string) => void;
  onClose: () => void;
}) {
  const t = useT();
  return (
    <>
      <Splitter
        label={t("history.resize")}
        orientation="vertical"
        pane="after"
        size={width}
        onResize={onWidth}
        {...HISTORY_PANEL}
      />
      <HistoryPanel
        conn={conn}
        width={width}
        host={host}
        onInsert={onInsert}
        onClose={onClose}
      />
    </>
  );
}

const keyOf = (e: HistoryEntry) => `${e.at}\0${e.statement}`;

/** A day group's heading: Today, Yesterday, else the date. */
function useDayLabel() {
  const t = useT();
  return (day: 0 | 1 | string) => {
    if (day === 0) return t("history.today");
    if (day === 1) return t("history.yesterday");
    const [y, m, d] = String(day).split("-").map(Number);
    return new Date(y, m - 1, d).toLocaleDateString(locale(), {
      year: "numeric",
      month: "long",
      day: "numeric",
      weekday: "short",
    });
  };
}

/**
 * The statements run on a connection, newest first by day. Clicking one shows it
 * in full; double-clicking puts it in the editor. It never runs anything.
 */
export function HistoryPanel({
  conn,
  width,
  host,
  onInsert,
  onClose,
}: {
  conn: Connection;
  width: number;
  host: Host;
  /** Puts text at the editor's cursor. */
  onInsert: (statement: string) => void;
  onClose: () => void;
}) {
  const t = useT();
  const dayLabel = useDayLabel();
  const [entries, setEntries] = useState<HistoryEntry[] | null>(null);
  // What the user chose in the connection's settings; null: never chose.
  const [choice, setChoice] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [db, setDb] = useState("");
  const [selected, setSelected] = useState<string | null>(null);

  // `conn` is a new object after each save: saving as Production deletes the history and the
  // Record choice may have changed, so the panel loads again rather than show what is gone.
  const load = useCallback(async () => {
    try {
      const [list, pref] = await Promise.all([
        api.historyList(conn.id),
        api.historyEnabled(conn.id),
      ]);
      setEntries(list);
      setChoice(pref);
      setError(null);
    } catch (e) {
      setError(toAppError(e).message);
    }
  }, [conn]);
  useEffect(() => {
    load();
    // New runs show up while the panel is open.
    return onHistoryRecorded((id) => {
      if (id === conn.id) load();
    });
  }, [conn.id, load]);

  const shown = useMemo(
    () => filterEntries(entries ?? [], query, db === "" ? null : db),
    [entries, query, db],
  );
  const groups = useMemo(() => groupByDay(shown, Date.now()), [shown]);
  const databases = useMemo(() => databasesOf(entries ?? []), [entries]);
  const picked = shown.find((e) => keyOf(e) === selected) ?? null;

  const clear = async () => {
    const sure = await host.confirm({
      title: t("history.clearTitle"),
      message: t("history.clearMessage", { name: conn.name }),
      confirmLabel: t("history.clearConfirm"),
    });
    if (!sure) return;
    try {
      await clearHistory(conn.id);
      setSelected(null);
      await load();
      host.notify(t("history.cleared"));
    } catch (e) {
      host.notify(toAppError(e).message, "error");
    }
  };

  const time = (at: number) =>
    new Date(at).toLocaleTimeString(locale(), {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });

  return (
    <aside
      className="history-panel"
      style={{ width }}
      aria-label={t("history.title")}
    >
      <header className="history-head">
        <strong>{t("history.title")}</strong>
        <span className="spacer" />
        <button
          type="button"
          className="btn compact"
          disabled={!entries || entries.length === 0}
          onClick={clear}
        >
          {t("history.clear")}
        </button>
        <IconButton icon="close" label={t("history.close")} onClick={onClose} />
      </header>
      <div className="history-filters">
        <input
          className="history-search"
          type="text"
          value={query}
          placeholder={t("history.search")}
          aria-label={t("history.search")}
          onChange={(e) => setQuery(e.target.value)}
        />
        <select
          className="history-database"
          value={db}
          aria-label={t("history.database")}
          onChange={(e) => setDb(e.target.value)}
        >
          <option value="">{t("history.allDatabases")}</option>
          {databases.map((name) => (
            <option key={name} value={name}>
              {name}
            </option>
          ))}
        </select>
      </div>
      {!recordsHistory(choice, conn.production) && (
        <p className="history-note warn">
          {t(conn.production ? "history.offProduction" : "history.off")}
        </p>
      )}
      <div className="history-list">
        {error ? (
          <p className="history-note danger">
            {t("history.loadFailed", { message: error })}
          </p>
        ) : entries === null ? null : groups.length === 0 ? (
          <p className="history-note muted">
            {entries.length === 0 ? t("history.empty") : t("history.noMatch")}
          </p>
        ) : (
          groups.map((g) => (
            <section key={g.day} className="history-day">
              <h4>{dayLabel(g.day)}</h4>
              <ul>
                {g.items.map((e) => (
                  <li key={keyOf(e)}>
                    <button
                      type="button"
                      className={
                        keyOf(e) === selected
                          ? "history-row selected"
                          : "history-row"
                      }
                      onClick={() => setSelected(keyOf(e))}
                      onDoubleClick={() => onInsert(e.statement)}
                    >
                      <span className="history-meta">
                        <span
                          className={e.ok ? "ok" : "danger"}
                          role="img"
                          aria-label={
                            e.ok ? t("history.okRun") : t("history.failedRun")
                          }
                        >
                          <Icon name={e.ok ? "check" : "close"} />
                        </span>
                        <span>{time(e.at)}</span>
                        {e.db !== null && (
                          <span className="muted history-db">{e.db}</span>
                        )}
                        <span className="spacer" />
                        <span className="muted">
                          {formatDuration(e.durationMs)}
                        </span>
                      </span>
                      <code className="history-sql">
                        {oneLine(e.statement)}
                      </code>
                    </button>
                  </li>
                ))}
              </ul>
            </section>
          ))
        )}
      </div>
      <div className="history-preview">
        {picked ? (
          <>
            <pre className="history-full">{picked.statement}</pre>
            <p
              className={
                picked.ok ? "muted history-result" : "danger history-result"
              }
            >
              {picked.ok
                ? [
                    picked.rows !== null && rowsText(picked.rows),
                    picked.affected !== null &&
                      t("run.affected", {
                        n: picked.affected.toLocaleString(locale()),
                      }),
                    formatDuration(picked.durationMs),
                  ]
                    .filter(Boolean)
                    .join(" · ")
                : (picked.error ?? t("run.cancelled"))}
            </p>
            <div className="history-actions">
              <button
                type="button"
                className="btn compact"
                onClick={() => host.copy(picked.statement, t("history.copied"))}
              >
                <Icon name="copy" />
                {t("history.copy")}
              </button>
              <button
                type="button"
                className="btn compact"
                title={t("history.insertTip")}
                onClick={() => onInsert(picked.statement)}
              >
                <Icon name="insert" />
                {t("history.insert")}
              </button>
            </div>
          </>
        ) : (
          <p className="muted history-note">{t("history.pick")}</p>
        )}
      </div>
    </aside>
  );
}
