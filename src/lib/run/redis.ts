import { lineAt, splitLines } from "../redisCli/lines";
import type { EngineRunner } from "./types";

/**
 * Redis: a text is a script of commands, one per line (a newline inside quotes
 * stays in the string). The CLI (`RedisCli.tsx`) runs them in the app: it splits a pasted
 * script with `split`. Nothing can be stopped or counted: each command is one round trip.
 */
export const redisRunner: EngineRunner = {
  scripts: true,
  statementAt: lineAt,
  split: splitLines,
};
