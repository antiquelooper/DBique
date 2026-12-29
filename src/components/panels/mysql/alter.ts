// The edit state of Table info: pure functions, so the panel only wires them to
// inputs. `startEdit` turns the loaded definition into rows; every change returns a new state;
// `buildDesired` turns the rows back into the definition the backend diffs against the loaded one.

import { t } from "../../../lib/i18n";
import type {
  MysqlColumnDef,
  MysqlColumnDefault,
  MysqlIndexDef,
  MysqlIndexKind,
  MysqlTableDef,
  MysqlTableOptions,
} from "../../../lib/types";

export interface EditColumn {
  /** Stable across edits: React key and what indexes point at. */
  uid: number;
  /** The column's name in the loaded table; null for one added here. */
  origin: string | null;
  dropped: boolean;
  pk: boolean;
  def: MysqlColumnDef;
}

export interface EditIndexPart {
  /** uid of the column; null for a functional part, which has an expression. */
  col: number | null;
  expression: string | null;
  prefix: number | null;
  desc: boolean;
}

export interface EditIndex {
  uid: number;
  /** The index's name in the loaded table; null for one added here. */
  origin: string | null;
  dropped: boolean;
  name: string;
  kind: MysqlIndexKind;
  parts: EditIndexPart[];
  comment: string;
}

export interface EditState {
  /** In table order; a column marked for drop keeps its place. */
  columns: EditColumn[];
  indexes: EditIndex[];
  options: MysqlTableOptions;
  /** The next uid. */
  next: number;
}

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

export function startEdit(def: MysqlTableDef): EditState {
  let next = 0;
  const columns: EditColumn[] = def.columns.map((c) => ({
    uid: next++,
    origin: c.name,
    dropped: false,
    pk: def.primaryKey.some((k) => same(k, c.name)),
    def: c,
  }));
  const indexes: EditIndex[] = def.indexes.map((i) => ({
    uid: next++,
    origin: i.name,
    dropped: false,
    name: i.name,
    kind: i.kind,
    comment: i.comment,
    parts: i.columns.map((p) => ({
      col: columns.find((c) => same(c.def.name, p.name))?.uid ?? null,
      expression: p.expression,
      prefix: p.prefix,
      desc: p.desc,
    })),
  }));
  return { columns, indexes, options: { ...def.options }, next };
}

/** The definition to diff against the loaded one: dropped columns gone, and gone from the keys too. */
export function buildDesired(
  state: EditState,
  loaded: MysqlTableDef,
): MysqlTableDef {
  const live = state.columns.filter((c) => !c.dropped);
  const nameOf = new Map(live.map((c) => [c.uid, c.def.name]));
  const columns = live.map((c) =>
    c.origin !== null && c.origin !== c.def.name
      ? { ...c.def, renamedFrom: c.origin }
      : c.def,
  );
  // An untouched key keeps the order it has; a changed one follows the table's column order.
  const flagged = live.filter((c) => c.pk);
  const untouched =
    flagged.length === loaded.primaryKey.length &&
    flagged.every(
      (c) =>
        c.origin !== null &&
        loaded.primaryKey.some((k) => same(k, c.origin ?? "")),
    );
  const primaryKey = untouched
    ? loaded.primaryKey
        .map((k) => live.find((c) => c.origin !== null && same(c.origin, k)))
        .flatMap((c) => (c ? [c.def.name] : []))
    : flagged.map((c) => c.def.name);
  const indexes: MysqlIndexDef[] = state.indexes
    .filter((i) => !i.dropped)
    .flatMap((i) => {
      const columns = i.parts.flatMap((p) => {
        const name = p.col === null ? "" : nameOf.get(p.col);
        if (name === undefined) return [];
        return [
          { name, prefix: p.prefix, desc: p.desc, expression: p.expression },
        ];
      });
      // MySQL drops a dropped column from its indexes, and an index left without columns.
      return columns.length === 0
        ? []
        : [{ name: i.name, kind: i.kind, columns, comment: i.comment }];
    });
  return { columns, primaryKey, indexes, options: state.options };
}

function equal(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (typeof a !== "object" || typeof b !== "object" || !a || !b) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const x = a as Record<string, unknown>;
  const y = b as Record<string, unknown>;
  const keys = Object.keys(x);
  return (
    keys.length === Object.keys(y).length &&
    keys.every((k) => k in y && equal(x[k], y[k]))
  );
}

/** Whether the rows differ from the loaded table at all. */
export function isDirty(state: EditState, loaded: MysqlTableDef): boolean {
  return !equal(
    buildDesired(state, loaded),
    buildDesired(startEdit(loaded), loaded),
  );
}

/** What changed, for the bar: "1 column added", "2 columns changed", … */
export function describeChanges(
  state: EditState,
  loaded: MysqlTableDef,
): string[] {
  const start = startEdit(loaded);
  const was = new Map(start.columns.map((c) => [c.uid, c]));
  const wasIndex = new Map(start.indexes.map((i) => [i.uid, i]));
  const kept = state.columns.filter((c) => c.origin !== null && !c.dropped);
  const added = state.columns.filter((c) => c.origin === null).length;
  const dropped = state.columns.filter((c) => c.dropped).length;
  const changed = kept.filter((c) => {
    const before = was.get(c.uid);
    return !before || before.pk !== c.pk || !equal(before.def, c.def);
  }).length;
  const keptUids = new Set(kept.map((c) => c.uid));
  const order = (cols: EditColumn[]) =>
    cols.filter((c) => keptUids.has(c.uid)).map((c) => c.uid);
  const reordered = !equal(order(state.columns), order(start.columns));
  const indexAdded = state.indexes.filter((i) => i.origin === null).length;
  const indexDropped = state.indexes.filter((i) => i.dropped).length;
  const indexChanged = state.indexes.filter((i) => {
    const before = wasIndex.get(i.uid);
    return before && !i.dropped && !equal(before, i);
  }).length;
  const o = state.options;
  const w = loaded.options;
  const options = [
    o.engine !== w.engine && t("panels.alter.optEngine"),
    o.collation !== w.collation &&
      (o.convert
        ? t("panels.alter.optCollationConvert")
        : t("panels.alter.optCollation")),
    o.comment !== w.comment && t("panels.alter.optComment"),
    o.autoIncrement !== w.autoIncrement && t("panels.alter.optAutoIncrement"),
  ].filter((x): x is string => Boolean(x));
  return [
    added > 0 &&
      t(
        added === 1 ? "panels.alter.colAddedOne" : "panels.alter.colAddedMany",
        {
          n: added,
        },
      ),
    changed > 0 &&
      t(
        changed === 1
          ? "panels.alter.colChangedOne"
          : "panels.alter.colChangedMany",
        { n: changed },
      ),
    reordered && t("panels.alter.colMoved"),
    dropped > 0 &&
      t(
        dropped === 1 ? "panels.alter.colDropOne" : "panels.alter.colDropMany",
        {
          n: dropped,
        },
      ),
    indexAdded > 0 &&
      t(
        indexAdded === 1
          ? "panels.alter.ixAddedOne"
          : "panels.alter.ixAddedMany",
        { n: indexAdded },
      ),
    indexChanged > 0 &&
      t(
        indexChanged === 1
          ? "panels.alter.ixChangedOne"
          : "panels.alter.ixChangedMany",
        { n: indexChanged },
      ),
    indexDropped > 0 &&
      t(
        indexDropped === 1
          ? "panels.alter.ixDropOne"
          : "panels.alter.ixDropMany",
        { n: indexDropped },
      ),
    options.length > 0 &&
      t("panels.alter.tableOptions", { options: options.join(", ") }),
  ].filter((x): x is string => Boolean(x));
}

// --- Changes ---

function patchColumn(
  s: EditState,
  uid: number,
  f: (c: EditColumn) => EditColumn,
): EditState {
  return { ...s, columns: s.columns.map((c) => (c.uid === uid ? f(c) : c)) };
}

export const setColumn = (
  s: EditState,
  uid: number,
  patch: Partial<MysqlColumnDef>,
): EditState =>
  patchColumn(s, uid, (c) => ({ ...c, def: { ...c.def, ...patch } }));

/**
 * A NOT NULL column cannot default to NULL, so that becomes "no default"; on a nullable column
 * "no default" and NULL mean the same, and NULL is what the server reports.
 */
export function setNullable(
  s: EditState,
  uid: number,
  nullable: boolean,
): EditState {
  return patchColumn(s, uid, (c) => {
    let next = c.def.default;
    if (nullable && next.kind === "none") next = { kind: "null" };
    else if (!nullable && next.kind === "null") next = { kind: "none" };
    return { ...c, def: { ...c.def, nullable, default: next } };
  });
}

/** A key column cannot be NULL, so turning the key on turns Null off. */
export function setPk(s: EditState, uid: number, pk: boolean): EditState {
  const next = patchColumn(s, uid, (c) => ({ ...c, pk }));
  return pk ? setNullable(next, uid, false) : next;
}

export function withDefaultKind(
  kind: MysqlColumnDefault["kind"],
  prev: MysqlColumnDefault,
): MysqlColumnDefault {
  const value = "value" in prev ? prev.value : "";
  switch (kind) {
    case "none":
    case "null":
      return { kind };
    case "literal":
    case "expr":
      return { kind, value };
  }
}

/** `CURRENT_TIMESTAMP`, with the same fractional digits as the column's type. */
export function currentTimestampFor(columnType: string): string {
  const digits = /\((\d)\)/.exec(columnType)?.[1];
  return digits ? `CURRENT_TIMESTAMP(${digits})` : "CURRENT_TIMESTAMP";
}

export function moveColumn(s: EditState, uid: number, by: -1 | 1): EditState {
  const at = s.columns.findIndex((c) => c.uid === uid);
  const to = at + by;
  if (at < 0 || to < 0 || to >= s.columns.length) return s;
  const columns = [...s.columns];
  [columns[at], columns[to]] = [columns[to], columns[at]];
  return { ...s, columns };
}

function freshName(s: EditState): string {
  let n = 1;
  while (s.columns.some((c) => same(c.def.name, `column_${n}`))) n++;
  return `column_${n}`;
}

/** A new column, at the start, after the column `after`, or (null) at the end. */
export function addColumn(
  s: EditState,
  where: "first" | number | null,
  columnType = "varchar(255)",
): EditState {
  const column: EditColumn = {
    uid: s.next,
    origin: null,
    dropped: false,
    pk: false,
    def: {
      name: freshName(s),
      columnType,
      nullable: true,
      default: { kind: "null" },
      autoIncrement: false,
      onUpdate: null,
      invisible: false,
      generated: null,
      comment: "",
      collation: null,
      srid: null,
      check: null,
    },
  };
  const at =
    where === "first"
      ? 0
      : where === null
        ? s.columns.length
        : s.columns.findIndex((c) => c.uid === where) + 1;
  const columns = [...s.columns];
  columns.splice(at, 0, column);
  return { ...s, columns, next: s.next + 1 };
}

/** Marks a column for drop, or takes the mark off. A column added here just goes away. */
export function toggleDropColumn(s: EditState, uid: number): EditState {
  const column = s.columns.find((c) => c.uid === uid);
  if (!column) return s;
  if (column.origin === null) {
    return { ...s, columns: s.columns.filter((c) => c.uid !== uid) };
  }
  return patchColumn(s, uid, (c) => ({ ...c, dropped: !c.dropped }));
}

export type IndexDraft = Pick<EditIndex, "name" | "kind" | "parts" | "comment">;

/** Replaces the index `uid` (an edit is a drop and an add), or with uid null adds one. */
export function saveIndex(
  s: EditState,
  uid: number | null,
  draft: IndexDraft,
): EditState {
  if (uid === null) {
    const index: EditIndex = {
      ...draft,
      uid: s.next,
      origin: null,
      dropped: false,
    };
    return { ...s, indexes: [...s.indexes, index], next: s.next + 1 };
  }
  return {
    ...s,
    indexes: s.indexes.map((i) => (i.uid === uid ? { ...i, ...draft } : i)),
  };
}

export function toggleDropIndex(s: EditState, uid: number): EditState {
  const index = s.indexes.find((i) => i.uid === uid);
  if (!index) return s;
  if (index.origin === null) {
    return { ...s, indexes: s.indexes.filter((i) => i.uid !== uid) };
  }
  return {
    ...s,
    indexes: s.indexes.map((i) =>
      i.uid === uid ? { ...i, dropped: !i.dropped } : i,
    ),
  };
}

export const setOptions = (
  s: EditState,
  patch: Partial<MysqlTableOptions>,
): EditState => ({ ...s, options: { ...s.options, ...patch } });

/** A name for a new index: `idx_a_b`. */
export function indexNameFor(s: EditState, parts: EditIndexPart[]): string {
  const names = parts.flatMap((p) => {
    const c = s.columns.find((c) => c.uid === p.col);
    return c ? [c.def.name] : [];
  });
  return names.length === 0 ? "" : `idx_${names.join("_")}`.slice(0, 64);
}

/** Names of the dropped columns an index still points at. */
export function droppedUses(s: EditState, i: EditIndex): string[] {
  return i.parts.flatMap((p) => {
    const c = s.columns.find((c) => c.uid === p.col);
    return c?.dropped ? [c.def.name] : [];
  });
}
