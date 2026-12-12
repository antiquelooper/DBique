import { api } from "./api.ts";
import { carriesSecret } from "./redisCli/history.ts";
import type { HistoryEntry, Kind, ScriptResult } from "./types";

// Markers of `carries_secret` in src-tauri/src/history.rs that are not Redis commands: keep the
// two in step, with the same cases in both tests. A `password` followed by `=`, a quote or `(`
// is a clause (`PASSWORD='x'`, PostgreSQL's `PASSWORD 'x'`, `PASSWORD('x')`); a quoted
// `'password'` is a value.
const SQL_MONGO_SECRET =
  /identified\s+(by|with)|set\s+password|(?<!['"])password\s*['"=(]|createuser|updateuser|changeuserpassword/i;

/**
 * The text to keep in saved tabs (localStorage, plain text): blank when it sets or sends a password,
 * as the history does not record such statements either.
 */
export const persistable = (text: string, kind?: Kind) =>
  (
    kind === "redis"
      ? text.split(/\r?\n/).some((l) => carriesSecret(l.trim()))
      : SQL_MONGO_SECRET.test(text)
  )
    ? ""
    : text;

// Query history. The backend keeps the entries; this is what the editor does with them.

/**
 * The history entries of the statements a run executed, in order; `dbs[i]` is the database
 * statement `i` ran in (a script may move on with `use`). Skipped statements have no outcome,
 * so they are left out.
 */
export function historyEntries(
  statements: string[],
  res: ScriptResult,
  startedAt: number,
  dbs: (string | null)[],
): HistoryEntry[] {
  let at = startedAt;
  return res.outcomes.map((o, i) => {
    const entry: HistoryEntry = {
      at,
      db: dbs[i] ?? null,
      statement: (statements[i] ?? "").trim(),
      durationMs: o.elapsedMs,
      ok: o.status === "ok",
      // A stopped statement has no error text: the panel words it in the reader's language.
      error: o.error ? o.error.message.split(/\r?\n/, 1)[0] : null,
      rows: o.result && o.result.columns.length > 0 ? o.rows : null,
      affected: o.result?.affected ?? null,
    };
    // Statements of a script run one after another, and no two share a start time (the panel keys rows by it).
    at += Math.max(o.elapsedMs, 1);
    return entry;
  });
}

const listeners = new Set<(connId: string) => void>();

/** Calls `listener` after history was recorded for a connection; returns the way to stop. */
export function onHistoryRecorded(listener: (connId: string) => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/**
 * Records statements that ran in a query tab. The backend ignores them while the connection's
 * history is off. Never rejects: history must not disturb the run it describes. Anything that runs
 * statements outside `Workspace.runStatements` (the Redis CLI) calls this too.
 */
export function recordHistory(connId: string, entries: HistoryEntry[]) {
  if (entries.length === 0) return;
  api.historyRecord(connId, entries).then(
    () => {
      for (const listener of listeners) listener(connId);
    },
    () => {},
  );
}

const clearedListeners = new Set<(connId: string) => void>();

/** Calls `listener` after a connection's history was cleared; returns the way to stop. */
export function onHistoryCleared(listener: (connId: string) => void) {
  clearedListeners.add(listener);
  return () => {
    clearedListeners.delete(listener);
  };
}

/** Clears a connection's history and tells the views that keep a copy (the Redis CLI's ↑ list). */
export async function clearHistory(connId: string) {
  await api.historyClear(connId);
  for (const listener of clearedListeners) listener(connId);
}

/** Whether a connection's history records: never for Production, else what the user chose (null: never chose, so on). */
export const recordsHistory = (choice: boolean | null, production: boolean) =>
  !production && (choice ?? true);

// What the history panel shows.

/** One line of a statement: whitespace runs become one space. */
export const oneLine = (statement: string) =>
  statement.replace(/\s+/g, " ").trim();

/** `12 ms`, `1.2 s`, `3 min 4 s`. */
export function formatDuration(ms: number): string {
  if (ms < 1000) return `${ms} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(ms < 10_000 ? 1 : 0)} s`;
  return `${Math.floor(ms / 60_000)} min ${Math.round((ms % 60_000) / 1000)} s`;
}

/** Entries whose statement contains `query` (any case), in database `db` (null: any). */
export function filterEntries(
  entries: HistoryEntry[],
  query: string,
  db: string | null,
): HistoryEntry[] {
  const needle = query.trim().toLowerCase();
  return entries.filter(
    (e) =>
      (db === null || e.db === db) &&
      (needle === "" || e.statement.toLowerCase().includes(needle)),
  );
}

/** The databases the entries ran in, sorted. */
export const databasesOf = (entries: HistoryEntry[]): string[] =>
  [...new Set(entries.flatMap((e) => (e.db === null ? [] : [e.db])))].sort();

export interface DayGroup {
  /** 0 = today, 1 = yesterday, else the local date `YYYY-MM-DD`. */
  day: 0 | 1 | string;
  items: HistoryEntry[];
}

const dateKey = (d: Date) =>
  [d.getFullYear(), d.getMonth() + 1, d.getDate()]
    .map((n) => String(n).padStart(2, "0"))
    .join("-");

/** Splits newest-first entries by local calendar day. */
export function groupByDay(entries: HistoryEntry[], now: number): DayGroup[] {
  const today = new Date(now);
  const yesterday = new Date(
    today.getFullYear(),
    today.getMonth(),
    today.getDate() - 1,
  );
  const groups: DayGroup[] = [];
  for (const entry of entries) {
    const key = dateKey(new Date(entry.at));
    const day =
      key === dateKey(today) ? 0 : key === dateKey(yesterday) ? 1 : key;
    const last = groups[groups.length - 1];
    if (last && last.day === day) last.items.push(entry);
    else groups.push({ day, items: [entry] });
  }
  return groups;
}
