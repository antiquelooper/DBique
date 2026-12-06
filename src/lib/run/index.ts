import type { Kind } from "../types";
import { mongoRunner } from "./mongo";
import { mysqlRunner } from "./mysql";
import { redisRunner } from "./redis";
import type { EngineRunner } from "./types";

export type { EngineRunner, Range, RunTarget } from "./types";

/** How each engine runs the editor's text; see `EngineRunner`. */
export const RUNNERS: Record<Kind, EngineRunner> = {
  mysql: mysqlRunner,
  mongodb: mongoRunner,
  redis: redisRunner,
};
