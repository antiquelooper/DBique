import { useSyncExternalStore } from "react";
import type { Label } from "./i18n";

// Workspace tab logic that needs no React: which tabs a bulk close removes and where a pinned tab
// goes, and the tabs kept for the next start.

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
export function setPinned<T extends { id: string; pinned?: boolean }>(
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
        !str(x.text)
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
export function capText(saved: SavedTabs): SavedTabs {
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

const MODE_KEY = "dbique.restoreTabs";

function readMode(): RestoreMode {
  try {
    const stored = localStorage.getItem(MODE_KEY);
    return RESTORE_MODES.find((m) => m === stored) ?? "ask";
  } catch {
    return "ask";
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
