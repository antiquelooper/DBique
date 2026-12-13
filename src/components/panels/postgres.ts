import type { ComponentType } from "react";
import type { PanelProps } from "../../lib/host";
import { ActivityPanel } from "./postgres/ActivityPanel";
import { NotifyPanel } from "./postgres/NotifyPanel";
import { ServerPanel } from "./postgres/ServerPanel";
import { TablePanel } from "./postgres/TablePanel";

/** PostgreSQL panels; keys start with "postgres.". */
export const POSTGRES_PANELS: Record<string, ComponentType<PanelProps>> = {
  "postgres.server": ServerPanel,
  "postgres.activity": ActivityPanel,
  "postgres.notify": NotifyPanel,
  "postgres.table": TablePanel,
};
