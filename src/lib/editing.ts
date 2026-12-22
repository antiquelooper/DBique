import type { Host } from "./host";
import type { Connection, QueryResult } from "./types";

// Editing a result in place: changes pile up in `Pending` and are applied together
// after the user reviews them. Each engine says whether a result can be edited and how to apply.

/**
 * Changes not yet applied. Rows are indexes into `QueryResult.rows` / `documents`; a cell key is
 * what the engine uses to name a value (MySQL: the column index; MongoDB: a dotted field path).
 */
export interface Pending {
  /** row → key → new value (MySQL: string or null; MongoDB: canonical Extended JSON). */
  cells: ReadonlyMap<number, ReadonlyMap<string, unknown>>;
  /** Rows to delete; a deleted row's cell edits are ignored. */
  deleted: ReadonlySet<number>;
  /** MongoDB: whole documents to put in place of a row's document (canonical Extended JSON). */
  replaced: ReadonlyMap<number, unknown>;
  /**
   * SQL: rows to insert, in the order the grid shows them above the result: key → value. A cell
   * left alone has no entry and is left out of the INSERT, which is neither NULL nor ''.
   */
  added: readonly ReadonlyMap<string, unknown>[];
}

export const NO_CHANGES: Pending = {
  cells: new Map(),
  deleted: new Set(),
  replaced: new Map(),
  added: [],
};

export function changeCount(p: Pending) {
  let cells = 0;
  for (const [row, keys] of p.cells)
    if (!p.deleted.has(row)) cells += keys.size;
  let replaced = 0;
  for (const row of p.replaced.keys()) if (!p.deleted.has(row)) replaced++;
  return { cells, replaced, deleted: p.deleted.size, added: p.added.length };
}

export const hasChanges = (p: Pending) =>
  p.cells.size > 0 ||
  p.deleted.size > 0 ||
  p.replaced.size > 0 ||
  p.added.length > 0;

/** Sets a cell's new value; `REVERT` drops the change. */
export const REVERT = Symbol("revert");

export function setCell(
  p: Pending,
  row: number,
  key: string,
  value: unknown | typeof REVERT,
): Pending {
  const cells = new Map(p.cells);
  const keys = new Map(cells.get(row));
  if (value === REVERT) keys.delete(key);
  else keys.set(key, value);
  if (keys.size === 0) cells.delete(row);
  else cells.set(row, keys);
  return { ...p, cells };
}

/** Marks rows for deletion; if all of them already are, unmarks them instead. */
export function toggleDeleted(p: Pending, rows: readonly number[]): Pending {
  if (rows.length === 0) return p;
  const deleted = new Set(p.deleted);
  const all = rows.every((r) => deleted.has(r));
  for (const r of rows) {
    if (all) deleted.delete(r);
    else deleted.add(r);
  }
  return { ...p, deleted };
}

/** Puts an empty new row on top. */
export const addRow = (p: Pending): Pending => ({
  ...p,
  added: [new Map(), ...p.added],
});

/** Fills in a cell of the new row `at`; `REVERT` leaves it out of the INSERT again. */
export function setAdded(
  p: Pending,
  at: number,
  key: string,
  value: unknown | typeof REVERT,
): Pending {
  const row = new Map(p.added[at]);
  if (value === REVERT) row.delete(key);
  else row.set(key, value);
  return { ...p, added: p.added.map((r, i) => (i === at ? row : r)) };
}

/** Drops new rows: there is nothing to undo, so they are gone at once. */
export const removeAdded = (p: Pending, at: readonly number[]): Pending =>
  at.length === 0
    ? p
    : { ...p, added: p.added.filter((_, i) => !at.includes(i)) };

/** Required cells of new rows that are still empty: the rows cannot be inserted yet. */
export const emptyRequired = (p: Pending, insert: InsertTarget) =>
  p.added.reduce(
    (n, row) => n + insert.required.filter((key) => !row.has(key)).length,
    0,
  );

export function setReplaced(
  p: Pending,
  row: number,
  doc: unknown | typeof REVERT,
): Pending {
  const replaced = new Map(p.replaced);
  if (doc === REVERT) replaced.delete(row);
  else replaced.set(row, doc);
  return { ...p, replaced };
}

/** What adding rows to an editable result needs to know about its columns. */
export interface InsertTarget {
  /** Columns that need a value but are not in the result: no row can be added. */
  missing: readonly string[];
  /** Cell keys that need a value. */
  required: readonly string[];
  /** The column whose cell a new row starts in. */
  first: number;
  /** What a cell left alone will hold, as the grid hints it; "" when nothing is known. */
  hint: (col: number) => string;
  /** Whether a new row may hold NULL in this cell key (a key column may, in SQLite). */
  nullable: (key: string) => boolean;
}

/** What an engine offers for one editable result. */
export interface EditTarget {
  /** The cell key behind a grid column, or null when the column cannot be edited. */
  gridKey: (col: number) => string | null;
  /** Why a column `gridKey` rejects cannot be edited, shown when the user tries; absent: no explanation. */
  why?: (col: number) => string | null;
  /** A grid edit's text as the value to store. Throws an Error whose message says why it is rejected. */
  fromText: (row: number, key: string, text: string) => unknown;
  /** A pending value as the grid shows it. */
  toText: (value: unknown) => string;
  /** Whether "Set to NULL" may store NULL in this cell key; absent when the engine has no such item. */
  nullable?: (key: string) => boolean;
  /** Present when rows can be added; `gridKey`, `fromText` (row -1) and `toText` serve them too. */
  insert?: InsertTarget;
  /** The statements `apply` will run, for the user to review. */
  preview: (p: Pending) => Promise<string>;
  /** Applies everything; resolves to a summary for a notice. */
  apply: (p: Pending) => Promise<string>;
}

/** An editable result, or why it is read-only. */
export type EditSupport = { target: EditTarget } | { readOnly: string };

export interface EditContext {
  conn: Connection;
  db?: string;
  /** The query text that produced `result`. */
  query: string;
  result: QueryResult;
  host: Host;
}

export interface EngineEditing {
  /** Decides once per result; may ask the backend (e.g. for the primary key). */
  prepare: (ctx: EditContext) => Promise<EditSupport>;
}

/** Edit state of the shown result, handed to the grid and the document view. */
export interface Editing {
  target: EditTarget;
  pending: Pending;
  setPending: (p: Pending) => void;
}
