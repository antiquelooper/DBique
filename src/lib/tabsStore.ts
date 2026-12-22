import { useSyncExternalStore } from "react";
import type { Label } from "./i18n";
import { LOG, type Run } from "./run/model.ts";
import type { RunTarget } from "./run/types.ts";
import type { Connection, ScriptResult } from "./types.ts";

// Workspace tab logic that needs no React: the open tabs and which one shows, which tabs a bulk
// close removes and where a pinned tab goes, and the tabs kept for the next start.

export interface TabInfo {
  id: string;
  pinned?: boolean;
  /** Every connection the tab uses (a comparison has two). */
  connIds: string[];
}

export type CloseMode = "others" | "right" | "connection" | "all";

/** Ids a bulk close removes, left to right. Pinned tabs stay. `connId` is for "connection". */
export function closeSet(
  tabs: TabInfo[],
  id: string,
  mode: CloseMode,
  connId?: string,
): string[] {
  const at = tabs.findIndex((t) => t.id === id);
  if (at < 0) return [];
  return tabs
    .filter((t, i) => {
      if (t.pinned) return false;
      if (mode === "others") return i !== at;
      if (mode === "right") return i > at;
      if (mode === "connection") {
        return connId !== undefined && t.connIds.includes(connId);
      }
      return true;
    })
    .map((t) => t.id);
}

/** Pinned tabs sit left: a newly pinned one goes after the others, an unpinned one before the unpinned. */
function setPinned<T extends { id: string; pinned?: boolean }>(
  tabs: T[],
  id: string,
  pinned: boolean,
): T[] {
  const tab = tabs.find((t) => t.id === id);
  if (!tab || !!tab.pinned === pinned) return tabs;
  const rest = tabs.filter((t) => t !== tab);
  const at = rest.filter((t) => t.pinned).length;
  return [...rest.slice(0, at), { ...tab, pinned }, ...rest.slice(at)];
}

/** One side of a schema comparison: a database, or one table or view of it. */
export interface DiffSide {
  connId: string;
  db: string;
  table?: string;
}

/** Editor text and the model behind it live in Monaco (keyed by `id`), not here. */
export interface QueryTab {
  kind: "query";
  id: string;
  connId: string;
  /** Current database; unset follows the connection's default. */
  db?: string;
  /** PostgreSQL: the schema put first in `search_path` for the tab's runs; unset follows the server. It belongs to `db`: another database clears it. */
  schema?: string;
  /** MySQL, PostgreSQL, SQLite: the tab runs on a connection of its own, which carries a transaction, settings and temporary tables from run to run. */
  keep?: boolean;
  /** Kept session: a transaction is open on it. Never saved. */
  txn?: boolean;
  /** Kept session: a run opened its connection, so finding it gone later is a loss. Never saved. */
  opened?: boolean;
  /** Tabs opened from a table/collection are named after it; the others are "Query". */
  title: string | null;
  /** Which object `title` came from, so opening it again shows this tab. */
  object: string | null;
  /** Numbers the unnamed tabs of all connections ("Query 2"). */
  seq: number;
  run: Run;
}

export interface KeyTab {
  kind: "key";
  id: string;
  connId: string;
  db: string;
  key: string;
  /** TYPE from the tree, for the tab's badge. */
  type: string | null;
  /** Shown in italics; the next key opened as a preview takes its place, until editing or double-clicking keeps it. */
  preview: boolean;
}

export interface DiffTab {
  kind: "diff";
  id: string;
  left: DiffSide;
  right: DiffSide;
}

interface PanelTab {
  kind: "panel";
  id: string;
  connId: string;
  db?: string;
  title: Label;
  panel: string;
  props: Record<string, unknown>;
}

/** Pinned tabs sit at the left, show only their icon and stay through bulk closes. */
export type Tab = (QueryTab | KeyTab | DiffTab | PanelTab) & {
  pinned?: boolean;
};

export interface State {
  tabs: Tab[];
  /** Id of the shown tab; null = none open. */
  active: string | null;
  /** Tab ids, most recently shown first. */
  recent: string[];
}

/**
 * The tabs to render: each mounts the first time it is shown and stays mounted after, so restored
 * tabs cost nothing (no editor, no server request) until opened. Closed tabs drop out.
 */
export function mountedTabs(
  s: State,
  before: ReadonlySet<string>,
): Set<string> {
  const ids = new Set<string>();
  for (const t of s.tabs) {
    if (t.id === s.active || before.has(t.id)) ids.add(t.id);
  }
  return ids;
}

/** The connection a query or key tab belongs to; a comparison tab has two, so none. */
export const connOf = (t: Tab | undefined) =>
  t && t.kind !== "diff" ? t.connId : undefined;

export const tabConnIds = (t: Tab) =>
  t.kind === "diff" ? [t.left.connId, t.right.connId] : [t.connId];

export const find = (s: State, id: string | null) =>
  s.tabs.find((t) => t.id === id);

export const show = (s: State, id: string): State => ({
  ...s,
  active: id,
  recent: [id, ...s.recent.filter((r) => r !== id)],
});

export const add = (s: State, tab: Tab): State =>
  show({ ...s, tabs: [...s.tabs, tab] }, tab.id);

export const patchKey = (
  s: State,
  id: string,
  patch: Partial<KeyTab>,
): State => ({
  ...s,
  tabs: s.tabs.map((t) =>
    t.id === id && t.kind === "key" ? { ...t, ...patch } : t,
  ),
});

/** Shows a key's tab: the open one (pinned unless this is a preview), else the connection's preview tab, replaced in place, else a new tab. */
export function showKey(s: State, tab: KeyTab): State {
  const open = find(s, tab.id);
  if (open) {
    const keep = open.kind === "key" && open.preview && !tab.preview;
    return show(keep ? patchKey(s, tab.id, { preview: false }) : s, tab.id);
  }
  const old = s.tabs.find(
    (t) => t.kind === "key" && t.preview && t.connId === tab.connId,
  );
  if (!tab.preview || !old) return add(s, tab);
  return show(
    {
      ...s,
      tabs: s.tabs.map((t) => (t === old ? tab : t)),
      recent: s.recent.filter((r) => r !== old.id),
    },
    tab.id,
  );
}

/** Closing the shown tab shows the nearest tab to its right that stays, else the nearest on its left. */
export function remove(s: State, ids: string[]): State {
  const gone = new Set(ids);
  const rest = {
    ...s,
    tabs: s.tabs.filter((t) => !gone.has(t.id)),
    recent: s.recent.filter((r) => !gone.has(r)),
  };
  if (s.active === null || !gone.has(s.active)) return rest;
  const i = s.tabs.findIndex((t) => t.id === s.active);
  const next =
    s.tabs.slice(i + 1).find((t) => !gone.has(t.id)) ??
    s.tabs
      .slice(0, i)
      .reverse()
      .find((t) => !gone.has(t.id));
  return next ? show(rest, next.id) : { ...rest, active: null };
}

/** Pins or unpins a tab (pinning a preview key tab also keeps it); pinned tabs go left. */
export const pin = (s: State, id: string, pinned: boolean): State => {
  const keep = pinned ? patchKey(s, id, { preview: false }) : s;
  return { ...s, tabs: setPinned(keep.tabs, id, pinned) };
};

export const patchQuery = (
  s: State,
  id: string,
  patch: Partial<QueryTab>,
): State => ({
  ...s,
  tabs: s.tabs.map((t) => {
    if (t.id !== id || t.kind !== "query") return t;
    // A schema belongs to its database. A tab on the default database has not named one, so
    // naming it moves nothing.
    const moved =
      t.db !== undefined &&
      patch.db !== undefined &&
      patch.db !== t.db &&
      !("schema" in patch);
    return moved ? { ...t, ...patch, schema: undefined } : { ...t, ...patch };
  }),
});

/** The number for a new unnamed query tab: one past the highest of any connection ("Query 3"). */
export const nextSeq = (s: State): number =>
  Math.max(
    0,
    ...s.tabs.flatMap((t) =>
      t.kind === "query" && t.title === null ? [t.seq] : [],
    ),
  ) + 1;

/**
 * A query tab moves to database `db` (the chip, `USE`, the tree). A tab opened from a table that
 * moves away from the table's database stops being that table's tab, so the tree's highlight
 * follows `db` and opening the table again opens a new tab.
 */
export const moveDb = (s: State, id: string, db: string): State => {
  const tab = find(s, id);
  if (tab?.kind !== "query") return s;
  const leaves = tab.object !== null && tab.object.split("\0")[1] !== db;
  return patchQuery(s, id, leaves ? { db, object: null } : { db });
};

/**
 * Where `tab`'s statements run in database `db`: PostgreSQL adds the schema (the tab's, or the
 * one a result remembers), and a tab that keeps its session names itself.
 */
export const targetOf = (
  tab: QueryTab,
  c: Connection,
  db: string | null,
  schema: string | null | undefined = tab.schema,
): RunTarget => ({
  connId: c.id,
  db,
  schema: schema ?? null,
  keep: tab.keep ? tab.id : null,
  // Finding its connection gone is then a loss to report, not a first use.
  resumed: tab.keep === true && (tab.opened === true || tab.txn === true),
});

/** What a run on a tab's kept session says about it: whether a transaction is open, and whether its connection is. */
export const sessionOf = (
  tab: QueryTab,
  res: ScriptResult,
): Partial<QueryTab> =>
  tab.keep ? { txn: res.transaction === true, opened: res.ended !== true } : {};

/** The connection's query tab shown last. */
export function recentQuery(s: State, connId: string): QueryTab | undefined {
  for (const id of s.recent) {
    const t = find(s, id);
    if (t?.kind === "query" && t.connId === connId) return t;
  }
}

/** Which result (or the log) a query tab shows. */
export function shownOf(s: State, tabId: string): number {
  const tab = find(s, tabId);
  return tab?.kind === "query" ? tab.run.shown : LOG;
}

interface SavedSide {
  connId: string;
  db: string;
  table?: string;
}

/** What it takes to reopen a tab; results and unapplied edits are not part of it. */
export type SavedTab = { pinned: boolean } & (
  | {
      kind: "query";
      connId: string;
      db?: string;
      title: string | null;
      object: string | null;
      seq: number;
      text: string;
      schema?: string;
      keep?: boolean;
    }
  | {
      kind: "key";
      connId: string;
      db: string;
      key: string;
      type: string | null;
      preview: boolean;
    }
  | {
      kind: "panel";
      id: string;
      connId: string;
      db?: string;
      title: Label;
      panel: string;
      props: Record<string, unknown>;
    }
  | { kind: "diff"; left: SavedSide; right: SavedSide }
);

export interface SavedTabs {
  tabs: SavedTab[];
  /** Index into `tabs` of the shown one; null = none. */
  active: number | null;
}

/** The open tabs to keep; `text` reads a query tab's text from where it lives, mounted or not. */
export function snapshotTabs(
  s: State,
  text: (t: QueryTab) => string,
): SavedTabs {
  const tabs = s.tabs.map((t): SavedTab => {
    const pinned = t.pinned === true;
    if (t.kind === "query") {
      return {
        kind: "query",
        pinned,
        connId: t.connId,
        db: t.db,
        title: t.title,
        object: t.object,
        seq: t.seq,
        text: text(t),
        schema: t.schema,
        keep: t.keep,
      };
    }
    if (t.kind === "key") {
      return {
        kind: "key",
        pinned,
        connId: t.connId,
        db: t.db,
        key: t.key,
        type: t.type,
        preview: t.preview,
      };
    }
    if (t.kind === "panel") {
      return {
        kind: "panel",
        pinned,
        id: t.id,
        connId: t.connId,
        db: t.db,
        title: t.title,
        panel: t.panel,
        props: t.props,
      };
    }
    return { kind: "diff", pinned, left: t.left, right: t.right };
  });
  const active = s.tabs.findIndex((t) => t.id === s.active);
  return { tabs, active: active < 0 ? null : active };
}

/** localStorage is 5 MB per origin; these keep a saved set far below that. */
const MAX_TEXT = 100_000;
const MAX_TOTAL_TEXT = 1_000_000;

const isObj = (x: unknown): x is Record<string, unknown> =>
  typeof x === "object" && x !== null && !Array.isArray(x);
const str = (x: unknown): x is string => typeof x === "string";
const optStr = (x: unknown): x is string | undefined =>
  x === undefined || str(x);
const nullStr = (x: unknown): x is string | null => x === null || str(x);
const isLabel = (x: unknown): x is Label =>
  str(x) ||
  (isObj(x) && str(x.key) && (x.params === undefined || isObj(x.params)));

function parseSide(x: unknown): SavedSide | null {
  if (!isObj(x) || !str(x.connId) || !str(x.db) || !optStr(x.table)) {
    return null;
  }
  return { connId: x.connId, db: x.db, table: x.table };
}

function parseTab(x: unknown): SavedTab | null {
  if (!isObj(x)) return null;
  const pinned = x.pinned === true;
  switch (x.kind) {
    case "query":
      if (
        !str(x.connId) ||
        !optStr(x.db) ||
        !nullStr(x.title) ||
        !nullStr(x.object) ||
        typeof x.seq !== "number" ||
        !str(x.text) ||
        !optStr(x.schema)
      ) {
        return null;
      }
      return {
        kind: "query",
        pinned,
        connId: x.connId,
        db: x.db,
        title: x.title,
        object: x.object,
        seq: x.seq,
        text: x.text,
        schema: x.schema,
        keep: x.keep === true ? true : undefined,
      };
    case "key":
      if (
        !str(x.connId) ||
        !str(x.db) ||
        !str(x.key) ||
        !nullStr(x.type) ||
        typeof x.preview !== "boolean"
      ) {
        return null;
      }
      return {
        kind: "key",
        pinned,
        connId: x.connId,
        db: x.db,
        key: x.key,
        type: x.type,
        preview: x.preview,
      };
    case "panel":
      if (
        !str(x.id) ||
        !x.id.startsWith("panel\0") ||
        !str(x.connId) ||
        !optStr(x.db) ||
        !isLabel(x.title) ||
        !str(x.panel)
      ) {
        return null;
      }
      return {
        kind: "panel",
        pinned,
        id: x.id,
        connId: x.connId,
        db: x.db,
        title: x.title,
        panel: x.panel,
        props: isObj(x.props) ? x.props : {},
      };
    case "diff": {
      const left = parseSide(x.left);
      const right = parseSide(x.right);
      return left && right ? { kind: "diff", pinned, left, right } : null;
    }
    default:
      return null;
  }
}

/** Keeps the valid tabs of a stored value; null when nothing usable is left. */
export function parseSaved(raw: unknown): SavedTabs | null {
  if (!isObj(raw) || !Array.isArray(raw.tabs)) return null;
  const kept: { tab: SavedTab; index: number }[] = [];
  raw.tabs.forEach((x, index) => {
    const tab = parseTab(x);
    if (tab) kept.push({ tab, index });
  });
  if (kept.length === 0) return null;
  // `active` pointed into the unfiltered list.
  const at = kept.findIndex((k) => k.index === raw.active);
  return { tabs: kept.map((k) => k.tab), active: at < 0 ? null : at };
}

/** Cuts editor texts to the per-tab and overall caps, so a saved set always fits. */
function capText(saved: SavedTabs): SavedTabs {
  let budget = MAX_TOTAL_TEXT;
  return {
    ...saved,
    tabs: saved.tabs.map((t) => {
      if (t.kind !== "query") return t;
      const text = t.text.slice(0, Math.min(MAX_TEXT, budget));
      budget -= text.length;
      return { ...t, text };
    }),
  };
}

const TABS_KEY = "dbique.tabs";

/** Replaces the saved tabs; null (or none) forgets them. */
export function saveTabs(saved: SavedTabs | null) {
  try {
    if (saved && saved.tabs.length > 0) {
      localStorage.setItem(TABS_KEY, JSON.stringify(capText(saved)));
    } else {
      localStorage.removeItem(TABS_KEY);
    }
  } catch {
    // Over quota: no saved tabs is better than an older set that no longer matches.
    localStorage.removeItem(TABS_KEY);
  }
}

export function loadTabs(): SavedTabs | null {
  try {
    return parseSaved(JSON.parse(localStorage.getItem(TABS_KEY) ?? "null"));
  } catch {
    return null;
  }
}

export type RestoreMode = "always" | "ask" | "never";
export const RESTORE_MODES: RestoreMode[] = ["always", "ask", "never"];
export const DEFAULT_RESTORE: RestoreMode = "ask";

const MODE_KEY = "dbique.restoreTabs";

function readMode(): RestoreMode {
  try {
    const stored = localStorage.getItem(MODE_KEY);
    return RESTORE_MODES.find((m) => m === stored) ?? DEFAULT_RESTORE;
  } catch {
    return DEFAULT_RESTORE;
  }
}

let mode = readMode();
const listeners = new Set<() => void>();

const subscribe = (notify: () => void) => {
  listeners.add(notify);
  return () => {
    listeners.delete(notify);
  };
};

export const restoreMode = () => mode;

export function setRestoreMode(next: RestoreMode) {
  mode = next;
  localStorage.setItem(MODE_KEY, next);
  // "Never" also forgets what an earlier session left.
  if (next === "never") saveTabs(null);
  for (const notify of listeners) notify();
}

/** The "Restore tabs on startup" setting; Settings edits it, App reads it when the window closes. */
export const useRestoreMode = () =>
  useSyncExternalStore(subscribe, restoreMode);
