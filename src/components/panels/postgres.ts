import type { ComponentType } from "react";
import type { PanelProps } from "../../lib/host";
import { lazyComponent } from "../lazyComponent";
import { ActivityPanel } from "./postgres/ActivityPanel";
import { ExtensionsPanel } from "./postgres/ExtensionsPanel";
import { NotifyPanel } from "./postgres/NotifyPanel";
import { RolesPanel } from "./postgres/RolesPanel";
import { ServerPanel } from "./postgres/ServerPanel";
import { TablePanel } from "./postgres/TablePanel";

/** PostgreSQL panels; keys start with "postgres.". */
export const POSTGRES_PANELS: Record<string, ComponentType<PanelProps>> = {
  "postgres.server": ServerPanel,
  "postgres.activity": ActivityPanel,
  "postgres.notify": NotifyPanel,
  "postgres.roles": RolesPanel,
  "postgres.extensions": ExtensionsPanel,
  "postgres.table": TablePanel,
  // Schema compare loads with its first tab, not with the app.
  "postgres.compare": lazyComponent(() =>
    import("./postgres/SchemaComparePanel").then((m) => m.SchemaComparePanel),
  ),
};
