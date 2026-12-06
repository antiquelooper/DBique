import { api } from "../api";
import { lineAt, splitLines } from "../redisCli/lines";
import { replyToResult } from "../redisCli/reply";
import type { StatementOutcome } from "../types";
import { toAppError } from "../util";
import type { EngineRunner } from "./types";

/**
 * Redis: a text is a script of commands, one per line (a newline inside quotes
 * stays in the string). The CLI (`RedisCli.tsx`) is what runs them in the app: it splits a pasted
 * script with `split`, and `run` is the same sequence for callers that want results, not a
 * transcript. Nothing can be stopped or counted: each command is one round trip.
 */
export const redisRunner: EngineRunner = {
  scripts: true,
  statementAt: lineAt,
  split: splitLines,
  run: async ({ connId, db }, _requestId, statements, options) => {
    const outcomes: StatementOutcome[] = [];
    for (const line of statements) {
      const started = Date.now();
      try {
        const out = await api.redisCli(connId, line, db);
        const result = replyToResult(out.reply, out.elapsedMs);
        result.truncated = out.truncated;
        outcomes.push({
          status: "ok",
          elapsedMs: out.elapsedMs,
          result,
          rows: result.rows.length,
          dropped: false,
          error: null,
        });
      } catch (e) {
        outcomes.push({
          status: "error",
          elapsedMs: Date.now() - started,
          result: null,
          rows: 0,
          dropped: false,
          error: toAppError(e),
        });
        if (!options.continueOnError) break;
      }
    }
    return { outcomes, cancelled: false };
  },
};
