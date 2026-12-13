import { api } from "../../lib/api";
import type { GridMenuContext } from "../../lib/host";
import type { MenuEntry } from "../ContextMenu";
import { type GridEngine, gridMenu } from "./mysql-grid";

/** A PostgreSQL result's origin is database, schema and table; a foreign key stays in the database. */
const postgresGrid: GridEngine = {
  keys: (connId, t) =>
    api.postgresTableKeys(connId, t.db, t.schema ?? "", t.table),
  whereSql: (t, conditions, limit) =>
    api.postgresWhereSql(t.schema ?? "", t.table, conditions, limit),
  rowSql: (connId, statement, t, columns, rows) =>
    api.postgresRowSql(
      connId,
      statement,
      t && { database: t.db, schema: t.schema ?? "", table: t.table },
      columns,
      rows,
    ),
  referenced: (from, refSchema, table) => ({
    db: from.db,
    schema: refSchema,
    table,
  }),
  fold: (name) => name,
};

/** Right-click on a result cell or header of a PostgreSQL result. */
export const postgresGridMenu = (ctx: GridMenuContext): MenuEntry[] =>
  gridMenu(ctx, postgresGrid);
