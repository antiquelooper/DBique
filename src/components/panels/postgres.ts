import type { ComponentType } from "react";
import type { PanelProps } from "../../lib/host";
import { TablePanel } from "./postgres/TablePanel";

/** PostgreSQL panels; keys start with "postgres.". */
export const POSTGRES_PANELS: Record<string, ComponentType<PanelProps>> = {
  "postgres.table": TablePanel,
};
