import type { ComponentType } from "react";
import type { PanelProps } from "../../lib/host";
import { MONGO_PANELS } from "./mongo";
import { MYSQL_PANELS } from "./mysql";
import { POSTGRES_PANELS } from "./postgres";
import { REDIS_PANELS } from "./redis";
import { SQLITE_PANELS } from "./sqlite";

/** Workspace tab bodies opened with `host.openPanel`, by registry key ("mysql.processlist"). */
export const PANELS: Record<string, ComponentType<PanelProps>> = {
  ...MYSQL_PANELS,
  ...POSTGRES_PANELS,
  ...MONGO_PANELS,
  ...REDIS_PANELS,
  ...SQLITE_PANELS,
};
