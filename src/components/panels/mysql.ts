import type { ComponentType } from "react";
import type { PanelProps } from "../../lib/host";
import { DatabasePanel } from "./mysql/DatabasePanel";
import { NewTablePanel } from "./mysql/NewTablePanel";
import { ProcessListPanel } from "./mysql/ProcessListPanel";
import { ServerPanel } from "./mysql/ServerPanel";
import { TablePanel } from "./mysql/TablePanel";
import { UsersPanel } from "./mysql/UsersPanel";

/** MySQL panels; keys start with "mysql.". */
export const MYSQL_PANELS: Record<string, ComponentType<PanelProps>> = {
  "mysql.server": ServerPanel,
  "mysql.database": DatabasePanel,
  "mysql.processlist": ProcessListPanel,
  "mysql.users": UsersPanel,
  "mysql.table": TablePanel,
  "mysql.newTable": NewTablePanel,
};
