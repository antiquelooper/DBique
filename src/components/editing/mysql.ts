import { api } from "../../lib/api";
import type { EditTarget, EngineEditing, Pending } from "../../lib/editing";
import { locale, t } from "../../lib/i18n";
import type { ColumnKind, MysqlRowEdit } from "../../lib/types";

/** `0x` and whole bytes: how a binary cell is shown, and the only way to write one (the backend takes only a lowercase `0x`). */
const HEX = /^0x([0-9a-fA-F]{2})*$/;

interface Column {
  column: string;
  kind: ColumnKind;
}

/**
 * MySQL result editing. A result is editable when its columns come from one table
 * (computed ones just stay read-only) and hold that table's whole primary key: the key of the
 * original row is what finds it again on apply. The grid's cell key is the column index.
 */
export const mysqlEditing: EngineEditing = {
  prepare: async ({ conn, result }) => {
    const sources = result.sources ?? [];
    const own = sources.filter((s) => s.db && s.table && s.column);
    const first = own[0];
    if (!first?.db || !first.table) return { readOnly: t("edit.notTable") };
    const { db, table, alias } = first;
    if (
      own.some((s) => s.db !== db || s.table !== table || s.alias !== alias)
    ) {
      return { readOnly: t("edit.severalTables") };
    }
    const name = `${db}.${table}`;
    // Details only feed "Set to NULL"; without them the item is simply not offered.
    const [{ primaryKey }, details] = await Promise.all([
      api.mysqlTableKeys(conn.id, db, table),
      api.mysqlTableDetails(conn.id, db, table).catch(() => null),
    ]);
    if (primaryKey.length === 0) {
      return { readOnly: t("edit.noPk", { name }) };
    }

    // The same column selected twice is editable once, at its first place.
    const seen = new Set<string>();
    const editable = sources.map((s): Column | null => {
      if (!s.column || seen.has(s.column.toLowerCase())) return null;
      seen.add(s.column.toLowerCase());
      return { column: s.column, kind: s.kind };
    });
    // Grid columns whose table column accepts NULL (one missing from the details does not).
    const nullableNames = new Set(
      details?.columns
        .filter((c) => c.nullable)
        .map((c) => c.name.toLowerCase()),
    );
    const nullable = new Set(
      editable.flatMap((c, i) =>
        c && nullableNames.has(c.column.toLowerCase()) ? [i] : [],
      ),
    );
    const pk: (Column & { at: number })[] = [];
    const missing: string[] = [];
    for (const key of primaryKey) {
      const at = sources.findIndex(
        (s) => s.column?.toLowerCase() === key.toLowerCase(),
      );
      const c = editable[at];
      if (c) pk.push({ ...c, at });
      else missing.push(key);
    }
    if (missing.length > 0) {
      return {
        readOnly: t("edit.pkMissing", { columns: missing.join(", ") }),
      };
    }

    // Deleted rows drop their cell edits; every row is found by its original key cells.
    const edits = (p: Pending): MysqlRowEdit[] =>
      [...new Set([...p.deleted, ...p.cells.keys()])]
        .sort((a, b) => a - b)
        .map((row) => {
          const key = pk.map(({ at, column, kind }) => ({
            column,
            kind,
            value: result.rows[row][at],
          }));
          if (p.deleted.has(row)) return { key, delete: true, set: [] };
          const set = [...(p.cells.get(row) ?? [])].flatMap(([k, value]) => {
            const c = editable[Number(k)];
            return c ? [{ ...c, value: value as string | null }] : [];
          });
          return { key, delete: false, set };
        });

    const target: EditTarget = {
      gridKey: (col) => (editable[col] ? String(col) : null),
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
      preview: (p) => api.mysqlEditPreview(db, table, edits(p)),
      apply: async (p) => {
        const r = await api.mysqlApplyEdits(conn.id, db, table, edits(p));
        const rows = (
          n: number,
          one: "edit.updatedOne" | "edit.deletedOne",
          many: "edit.updatedMany" | "edit.deletedMany",
        ) => (n === 1 ? t(one) : t(many, { n: n.toLocaleString(locale()) }));
        const parts = [
          r.updated > 0 &&
            rows(r.updated, "edit.updatedOne", "edit.updatedMany"),
          r.deleted > 0 &&
            rows(r.deleted, "edit.deletedOne", "edit.deletedMany"),
        ].filter(Boolean);
        return `${name}: ${parts.join(", ")}`;
      },
    };
    return { target };
  },
};
