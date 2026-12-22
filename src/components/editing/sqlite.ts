import { api } from "../../lib/api";
import type { EngineEditing } from "../../lib/editing";
import { t } from "../../lib/i18n";
import type { SqliteReadOnly } from "../../lib/types";
import { sqlEditTarget } from "./sql";

const WHY = {
  query: "sqliteresults.notPlain",
  missing: "sqliteresults.missing",
  view: "sqliteresults.view",
} as const satisfies Record<SqliteReadOnly, string>;

// SQLite folds the case of ASCII letters only.
const fold = (name: string) => name.replace(/[A-Z]/g, (c) => c.toLowerCase());

/**
 * SQLite result editing. A result is editable when it is a plain `SELECT` from one table whose
 * columns hold that table's primary key, or its `rowid` when it has none. SQLite reports a
 * column's table even through a view or subquery, so the backend checks the statement's shape
 * too (`sqlite_edit_info`).
 */
export const sqliteEditing: EngineEditing = {
  prepare: async ({ conn, query, result }) => {
    const sources = result.sources ?? [];
    const own = sources.filter((s) => s.db && s.table && s.column);
    const first = own[0];
    if (!first?.table) return { readOnly: t("edit.notTable") };
    const { db, table } = first;
    if (own.some((s) => s.db !== db || s.table !== table)) {
      return { readOnly: t("edit.severalTables") };
    }
    const info = await api.sqliteEditInfo(conn.id, table, query);
    if (info.readOnly) return { readOnly: t(WHY[info.readOnly]) };
    if (info.rowid && !own.some((s) => fold(s.column ?? "") === "rowid")) {
      return { readOnly: t("sqliteresults.noRowid", { name: table }) };
    }
    return sqlEditTarget(result, {
      name: table,
      fold,
      primaryKey: info.key,
      nullable: info.nullable,
      locked: info.locked,
      columns: info.columns,
      preview: (edits) => api.sqliteEditPreview(table, edits),
      apply: (edits) => api.sqliteApplyEdits(conn.id, table, edits),
    });
  },
};
