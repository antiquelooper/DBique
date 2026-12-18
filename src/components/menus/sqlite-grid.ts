import { api } from "../../lib/api";
import type { GridMenuContext } from "../../lib/host";
import type { MenuEntry } from "../ContextMenu";
import { type GridEngine, gridMenu } from "./mysql-grid";

/** A SQLite result's origin is a table of `main`, the one database of the file. */
const sqliteGrid: GridEngine = {
  keys: (connId, t) => api.sqliteTableKeys(connId, t.table),
  whereSql: (t, conditions, limit) =>
    api.sqliteWhereSql(t.table, conditions, limit),
  rowSql: (connId, statement, t, columns, rows) =>
    api.sqliteRowSql(connId, statement, t?.table ?? null, columns, rows),
  referenced: (from, _refSchema, table) => ({ db: from.db, table }),
  // SQLite folds the case of ASCII letters only.
  fold: (name) => name.replace(/[A-Z]/g, (c) => c.toLowerCase()),
};

/**
 * Right-click on a result cell or header of a SQLite result. The key lookups and row SQL name
 * tables of `main` only, so a column of an attached database counts as computed: SQL for it would
 * reach a `main` table of the same name.
 */
export const sqliteGridMenu = (ctx: GridMenuContext): MenuEntry[] =>
  gridMenu(
    {
      ...ctx,
      result: {
        ...ctx.result,
        sources:
          ctx.result.sources?.map((s) =>
            s.db === "main" ? s : { ...s, db: null, table: null, column: null },
          ) ?? null,
      },
    },
    sqliteGrid,
  );
