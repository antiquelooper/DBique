import { api } from "../../lib/api";
import type { EngineEditing } from "../../lib/editing";
import { t } from "../../lib/i18n";
import type { PgReadOnly } from "../../lib/types";
import { sqlEditTarget } from "./sql";

const WHY = {
  query: "pgresults.notPlain",
  missing: "pgresults.missing",
  view: "pgresults.view",
  matview: "pgresults.matview",
  foreign: "pgresults.foreign",
} as const satisfies Record<PgReadOnly, string>;

/**
 * PostgreSQL result editing. A result is editable when it is a plain `SELECT` from one table
 * whose columns hold that table's whole key (primary key, else a unique not-null one); views and
 * joins stay read-only. PostgreSQL names no alias for a column's table, so the backend checks
 * the statement's shape too (`postgres_edit_info`).
 */
export const postgresEditing: EngineEditing = {
  prepare: async ({ conn, query, result }) => {
    const sources = result.sources ?? [];
    const own = sources.filter((s) => s.db && s.schema && s.table && s.column);
    const first = own[0];
    if (!first?.db || !first.schema || !first.table) {
      return { readOnly: t("edit.notTable") };
    }
    const { db, schema, table } = first;
    if (
      own.some((s) => s.db !== db || s.schema !== schema || s.table !== table)
    ) {
      return { readOnly: t("edit.severalTables") };
    }
    const name = `${schema}.${table}`;
    const info = await api.postgresEditInfo(conn.id, db, schema, table, query);
    if (info.readOnly) return { readOnly: t(WHY[info.readOnly], { name }) };
    return sqlEditTarget(result, {
      name,
      fold: (column) => column,
      primaryKey: info.key,
      nullable: info.nullable,
      locked: info.locked,
      columns: info.columns,
      preview: (edits) => api.postgresEditPreview(schema, table, edits),
      apply: (edits) =>
        api.postgresApplyEdits(conn.id, db, schema, table, edits),
    });
  },
};
