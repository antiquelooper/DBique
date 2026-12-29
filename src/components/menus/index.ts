import type { GridMenuContext, Host } from "../../lib/host";
import type { Connection, Kind, ObjectNode } from "../../lib/types";
import type { MenuEntry } from "../ContextMenu";
import { mariadbMenus } from "./mariadb";
import { mongoMenus } from "./mongo";
import { mysqlMenus } from "./mysql";
import { postgresMenus } from "./postgres";
import { redisMenus } from "./redis";
import { sqliteMenus } from "./sqlite";

/**
 * An engine's own right-click items. The tree and the grid add them to their common items
 * (new query tab, open, copy name, refresh), so each builder returns only engine-specific entries.
 */
export interface EngineMenus {
  /** A connection row. */
  connection?: (conn: Connection, host: Host) => MenuEntry[];
  /** A database row (MySQL, MongoDB) or the Redis database picker's row. */
  database?: (conn: Connection, db: string, host: Host) => MenuEntry[];
  /** A PostgreSQL schema row. */
  schema?: (
    conn: Connection,
    db: string,
    schema: string,
    host: Host,
  ) => MenuEntry[];
  /** A table, view, collection or Redis key row. */
  object?: (conn: Connection, node: ObjectNode, host: Host) => MenuEntry[];
  /** Redis: a `:` folder of keys. `prefix` ends with ":". */
  keyFolder?: (
    conn: Connection,
    db: string,
    prefix: string,
    host: Host,
  ) => MenuEntry[];
  /** A result grid cell or column header. */
  grid?: (ctx: GridMenuContext) => MenuEntry[];
}

export const ENGINE_MENUS: Record<Kind, EngineMenus> = {
  mysql: mysqlMenus,
  mariadb: mariadbMenus,
  postgres: postgresMenus,
  sqlite: sqliteMenus,
  mongodb: mongoMenus,
  redis: redisMenus,
};

/** Joins groups with separators, skipping empty ones. */
export function joinGroups(...groups: MenuEntry[][]): MenuEntry[] {
  return groups
    .filter((g) => g.length > 0)
    .flatMap((g, i) => (i === 0 ? g : ["separator" as const, ...g]));
}
