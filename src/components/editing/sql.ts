import type {
  EditSupport,
  EditTarget,
  InsertTarget,
  Pending,
} from "../../lib/editing";
import { locale, t } from "../../lib/i18n";
import type {
  ColumnKind,
  MysqlEditReport,
  MysqlRowEdit,
  NewCell,
  QueryResult,
} from "../../lib/types";

/** `0x` and whole bytes: how a binary cell is shown, and the only way to write one (the backend takes only a lowercase `0x`). */
const HEX = /^0x([0-9a-fA-F]{2})*$/;

interface Column {
  column: string;
  kind: ColumnKind;
}

/** What an SQL engine's backend says about the one table a result is edited as. */
export interface SqlTable {
  /** `db.table` or `schema.table`, as the notice names it. */
  name: string;
  /** Makes column names comparable: MySQL's ignore case, PostgreSQL's do not. */
  fold: (name: string) => string;
  /** The columns that find a row again. */
  primaryKey: string[];
  /** Columns that accept NULL; absent, "Set to NULL" is not offered. */
  nullable?: string[];
  /** Columns no value can be written to. */
  locked?: string[];
  /** What a new row gets in each column left out; absent (or one missing): the server decides. */
  columns?: NewCell[];
  preview: (edits: MysqlRowEdit[]) => Promise<string>;
  apply: (edits: MysqlRowEdit[]) => Promise<MysqlEditReport>;
}

/**
 * The edit target of a result whose columns come from one table (computed ones just stay
 * read-only) and hold that table's whole primary key: the key of the original row is what finds it
 * again on apply. The grid's cell key is the column index.
 */
export function sqlEditTarget(
  result: QueryResult,
  table: SqlTable,
): EditSupport {
  const { name, fold, primaryKey } = table;
  if (primaryKey.length === 0) {
    return { readOnly: t("edit.noPk", { name }) };
  }
  const sources = result.sources ?? [];

  // The same column selected twice is editable once, at its first place.
  const seen = new Set<string>();
  const columns = sources.map((s): Column | null => {
    if (!s.column || seen.has(fold(s.column))) return null;
    seen.add(fold(s.column));
    return { column: s.column, kind: s.kind };
  });
  const locked = new Set(table.locked?.map(fold));
  const editable = columns.map((c) =>
    c && !locked.has(fold(c.column)) ? c : null,
  );
  // Grid columns whose table column accepts NULL (one missing from the list does not).
  const nullableNames = new Set(table.nullable?.map(fold));
  const nullable = new Set(
    editable.flatMap((c, i) =>
      c && nullableNames.has(fold(c.column)) ? [i] : [],
    ),
  );
  const pk: (Column & { at: number })[] = [];
  const missing: string[] = [];
  for (const key of primaryKey) {
    const at = sources.findIndex(
      (s) => s.column && fold(s.column) === fold(key),
    );
    const c = columns[at];
    if (c) pk.push({ ...c, at });
    else missing.push(key);
  }
  if (missing.length > 0) {
    return { readOnly: t("edit.pkMissing", { columns: missing.join(", ") }) };
  }

  // Every existing row is found by its original key cells.
  const keyOf = (row: number) =>
    pk.map(({ at, column, kind }) => ({
      column,
      kind,
      value: result.rows[row][at],
    }));
  const change = (k: string, value: unknown) => {
    const c = editable[Number(k)];
    return c ? [{ ...c, value: value as string | null }] : [];
  };
  // Deleted rows drop their cell edits. The backend runs the rows in this order too, so the rows
  // it names by number are the review's.
  const edits = (p: Pending): MysqlRowEdit[] => [
    ...[...p.deleted]
      .sort((a, b) => a - b)
      .map((row) => ({ key: keyOf(row), delete: true, set: [] })),
    ...[...p.cells]
      .filter(([row]) => !p.deleted.has(row))
      .sort(([a], [b]) => a - b)
      .map(([row, cells]) => ({
        key: keyOf(row),
        delete: false,
        set: [...cells].flatMap(([k, value]) => change(k, value)),
      })),
    ...p.added.map((cells) => ({
      key: [],
      delete: false,
      insert: true,
      // In the grid's column order, not the order of typing.
      set: [...cells]
        .sort(([a], [b]) => Number(a) - Number(b))
        .flatMap(([k, value]) => change(k, value)),
    })),
  ];

  const facts = new Map(table.columns?.map((c) => [fold(c.name), c]));
  const needed = (c: NewCell) =>
    !c.auto && c.default === null && !c.nullable && !locked.has(fold(c.name));
  const factOf = (c: Column | null | undefined) =>
    c ? facts.get(fold(c.column)) : undefined;
  const shown = new Set(editable.flatMap((c) => (c ? [fold(c.column)] : [])));
  const start = editable.findIndex((c) => c && !factOf(c)?.auto);
  const insert: InsertTarget = {
    missing: [...facts.values()]
      .filter((c) => needed(c) && !shown.has(fold(c.name)))
      .map((c) => c.name),
    required: editable.flatMap((c, i) => {
      const fact = factOf(c);
      return fact && needed(fact) ? [String(i)] : [];
    }),
    first: Math.max(0, start),
    hint: (col) => {
      const fact = factOf(columns[col]);
      if (fact?.auto) return t("edit.auto");
      if (!fact || locked.has(fold(fact.name))) return "";
      if (fact.default !== null) {
        return t("edit.default", { value: fact.default });
      }
      return fact.nullable ? "NULL" : t("edit.required");
    },
    nullable: (key) => {
      const fact = factOf(editable[Number(key)]);
      return !!fact && fact.nullable && !fact.auto;
    },
  };

  const target: EditTarget = {
    gridKey: (col) => (editable[col] ? String(col) : null),
    why: (col) =>
      editable[col]
        ? null
        : t(
            !sources[col]?.column
              ? "edit.computed"
              : columns[col]
                ? "edit.generated"
                : "edit.twice",
          ),
    // The server converts the text to the column's type; only binary text needs checking.
    fromText: (_row, key, text) => {
      const c = editable[Number(key)];
      if (c?.kind === "binary" && !HEX.test(text)) {
        throw new Error(t("edit.binary", { column: c.column }));
      }
      return text;
    },
    toText: (v) => (v === null ? "NULL" : String(v)),
    nullable: (key) => nullable.has(Number(key)),
    insert,
    preview: (p) => table.preview(edits(p)),
    apply: async (p) => {
      const r = await table.apply(edits(p));
      const rows = (
        n: number,
        one: "edit.updatedOne" | "edit.deletedOne" | "edit.insertedOne",
        many: "edit.updatedMany" | "edit.deletedMany" | "edit.insertedMany",
      ) => (n === 1 ? t(one) : t(many, { n: n.toLocaleString(locale()) }));
      const parts = [
        r.updated > 0 && rows(r.updated, "edit.updatedOne", "edit.updatedMany"),
        r.deleted > 0 && rows(r.deleted, "edit.deletedOne", "edit.deletedMany"),
        r.inserted > 0 &&
          rows(r.inserted, "edit.insertedOne", "edit.insertedMany"),
      ].filter(Boolean);
      return `${name}: ${parts.join(", ")}`;
    },
  };
  return { target };
}
