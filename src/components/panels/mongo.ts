import type { ComponentType } from "react";
import type { PanelProps } from "../../lib/host";
import { CollectionPanel } from "./mongo/CollectionPanel";
import { CurrentOpPanel } from "./mongo/CurrentOpPanel";
import { ServerPanel } from "./mongo/ServerPanel";
import { StatsPanel } from "./mongo/StatsPanel";
import { UsersPanel } from "./mongo/UsersPanel";

/** MongoDB panels; keys start with "mongo.". */
export const MONGO_PANELS: Record<string, ComponentType<PanelProps>> = {
  "mongo.server": ServerPanel,
  "mongo.currentOp": CurrentOpPanel,
  "mongo.users": UsersPanel,
  "mongo.collection": CollectionPanel,
  "mongo.stats": StatsPanel,
};
