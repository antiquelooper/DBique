import type { ComponentType } from "react";
import type { PanelProps } from "../../lib/host";
import { DatabasePanel } from "./sqlite/DatabasePanel";
import { NewTablePanel } from "./sqlite/NewTablePanel";
import { TablePanel } from "./sqlite/TablePanel";

/** SQLite panels; keys start with "sqlite.". */
export const SQLITE_PANELS: Record<string, ComponentType<PanelProps>> = {
  "sqlite.database": DatabasePanel,
  "sqlite.table": TablePanel,
  "sqlite.newTable": NewTablePanel,
};
