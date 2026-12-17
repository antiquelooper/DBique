import { type EngineMenus, joinGroups } from ".";
import { sqliteDatabaseMenus } from "./sqlite-database";
import { sqliteGridMenu } from "./sqlite-grid";
import { sqliteTableMenus } from "./sqlite-table";
import { sqliteTransferMenus } from "./sqlite-transfer";

// Each tool area builds its own items; a row shows the groups in this order.
const AREAS = [sqliteTableMenus, sqliteTransferMenus, sqliteDatabaseMenus];

export const sqliteMenus: EngineMenus = {
  connection: (conn, host) =>
    joinGroups(...AREAS.map((a) => a.connection(conn, host))),
  database: (conn, db, host) =>
    joinGroups(...AREAS.map((a) => a.database(conn, db, host))),
  object: (conn, node, host) =>
    joinGroups(...AREAS.map((a) => a.object(conn, node, host))),
  grid: sqliteGridMenu,
};
