import { api } from "../../lib/api";
import type { EngineEditing } from "../../lib/editing";
import { t } from "../../lib/i18n";
import { sqlEditTarget } from "./sql";

/** MariaDB: reads old versions of the rows. Their key is the current row's, so an edit would change that one. */
const READS_HISTORY = /\bfor\s+system_time\b/i;

/**
 * MySQL result editing. A result is editable when its columns come from one table
 * (computed ones just stay read-only) and hold that table's whole primary key (see
 * `sqlEditTarget`).
 */
export const mysqlEditing: EngineEditing = {
  prepare: async ({ conn, query, result }) => {
    if (READS_HISTORY.test(query)) return { readOnly: t("edit.history") };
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
    // Without the details "Set to NULL" is not offered, and a new row's empty cells say nothing.
    const [{ primaryKey }, details] = await Promise.all([
      api.mysqlTableKeys(conn.id, db, table),
      api.mysqlTableDetails(conn.id, db, table).catch(() => null),
    ]);
    return sqlEditTarget(result, {
      name: `${db}.${table}`,
      fold: (name) => name.toLowerCase(),
      primaryKey,
      nullable: details?.columns.filter((c) => c.nullable).map((c) => c.name),
      // `EXTRA` says `VIRTUAL GENERATED` or `STORED GENERATED`; the server refuses a value for them.
      // `DEFAULT_GENERATED` only marks a default that is an expression.
      locked: details?.columns
        .filter((c) => /\b(VIRTUAL|STORED) GENERATED\b/i.test(c.extra))
        .map((c) => c.name),
      columns: details?.columns.map((c) => ({
        name: c.name,
        auto: /\bauto_increment\b/i.test(c.extra),
        default: c.default === "" ? "''" : c.default,
        nullable: c.nullable,
      })),
      preview: (edits) => api.mysqlEditPreview(db, table, edits),
      apply: (edits) => api.mysqlApplyEdits(conn.id, db, table, edits),
    });
  },
};
