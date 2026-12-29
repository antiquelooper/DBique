import type { Kind } from "../types";
import { mariadbRunner } from "./mariadb";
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
  mariadb: mariadbRunner,
  postgres: postgresRunner,
  sqlite: sqliteRunner,
  mongodb: mongoRunner,
  redis: redisRunner,
};

/**
 * What ends the last statement of `body` before another one follows it, and where it goes: right
 * after that statement, since at the end of the text a trailing `--` comment would swallow it.
 * Null when the statement is already ended, or there is none.
 */
export function terminator(
  kind: Kind,
  body: string,
): { at: number; text: string } | null {
  const runner = RUNNERS[kind];
  const ranges = runner.split(body);
  const last = ranges[ranges.length - 1];
  if (!last) return null;
  const delimiter = runner.delimiterAt?.(body, last.end) ?? ";";
  // Whitespace and `/* */` comments may sit between the statement and its terminator.
  const rest = body.slice(last.end).replace(/^(?:\s|\/\*[\s\S]*?\*\/)+/, "");
  return rest.startsWith(delimiter) ? null : { at: last.end, text: delimiter };
}
