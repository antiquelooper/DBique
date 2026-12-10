import type { Kind } from "../types";
import { mongoRunner } from "./mongo";
import { mysqlRunner } from "./mysql";
import { postgresRunner } from "./postgres";
import { redisRunner } from "./redis";
import { sqliteRunner } from "./sqlite";
import type { EngineRunner } from "./types";

export type { EngineRunner, Range, RunTarget } from "./types";

/** How each engine runs the editor's text; see `EngineRunner`. */
export const RUNNERS: Record<Kind, EngineRunner> = {
  mysql: mysqlRunner,
  postgres: postgresRunner,
  sqlite: sqliteRunner,
  mongodb: mongoRunner,
  redis: redisRunner,
};
