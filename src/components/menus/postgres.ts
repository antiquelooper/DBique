import { type EngineMenus, joinGroups } from ".";
import { postgresGridMenu } from "./postgres-grid";
import { pgRolesMenus } from "./postgres-roles";
import { pgServerMenus } from "./postgres-server";
import { pgTableMenus } from "./postgres-table";
import { pgTransferMenus } from "./postgres-transfer";

// Each tool area builds its own items; a row shows the groups in this order.
const AREAS = [pgTableMenus, pgTransferMenus, pgServerMenus, pgRolesMenus];

export const postgresMenus: EngineMenus = {
  connection: (conn, host) =>
    joinGroups(...AREAS.map((a) => a.connection(conn, host))),
  database: (conn, db, host) =>
    joinGroups(...AREAS.map((a) => a.database(conn, db, host))),
  schema: (conn, db, schema, host) =>
    joinGroups(...AREAS.map((a) => a.schema(conn, db, schema, host))),
  object: (conn, node, host) =>
    joinGroups(...AREAS.map((a) => a.object(conn, node, host))),
  grid: postgresGridMenu,
};
