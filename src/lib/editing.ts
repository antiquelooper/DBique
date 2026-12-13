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
}

export const NO_CHANGES: Pending = {
  cells: new Map(),
  deleted: new Set(),
  replaced: new Map(),
};

export function changeCount(p: Pending) {
  let cells = 0;
  for (const [row, keys] of p.cells)
    if (!p.deleted.has(row)) cells += keys.size;
  let replaced = 0;
  for (const row of p.replaced.keys()) if (!p.deleted.has(row)) replaced++;
  return { cells, replaced, deleted: p.deleted.size };
}

export const hasChanges = (p: Pending) =>
  p.cells.size > 0 || p.deleted.size > 0 || p.replaced.size > 0;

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
