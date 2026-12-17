import type { ComponentType } from "react";
import type { PanelProps } from "../../lib/host";
import { DatabasePanel } from "./sqlite/DatabasePanel";

/** SQLite panels; keys start with "sqlite.". */
export const SQLITE_PANELS: Record<string, ComponentType<PanelProps>> = {
  "sqlite.database": DatabasePanel,
};
