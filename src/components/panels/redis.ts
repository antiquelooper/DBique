import type { ComponentType } from "react";
import type { PanelProps } from "../../lib/host";
import { ClientsPanel } from "./redis/ClientsPanel";
import { InfoPanel } from "./redis/InfoPanel";
import { MemoryPanel } from "./redis/MemoryPanel";
import { MonitorPanel } from "./redis/MonitorPanel";
import { PubSubPanel } from "./redis/PubSubPanel";
import { SlowlogPanel } from "./redis/SlowlogPanel";

/** Redis panels; keys start with "redis.". */
export const REDIS_PANELS: Record<string, ComponentType<PanelProps>> = {
  "redis.info": InfoPanel,
  "redis.slowlog": SlowlogPanel,
  "redis.clients": ClientsPanel,
  "redis.pubsub": PubSubPanel,
  "redis.monitor": MonitorPanel,
  "redis.memory": MemoryPanel,
};
