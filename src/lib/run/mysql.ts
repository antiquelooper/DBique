import { api } from "../api";
import { dependsOnSession } from "./session";
import { delimiterAt, splitSql, statementAt, usedDb } from "./split";
import type { EngineRunner } from "./types";

/** Statements MySQL can `EXPLAIN` (8.0 takes DML, not only SELECT). */
const EXPLAINABLE =
  /^[(\s]*(select|with|insert|update|delete|replace|table|values)\b/i;
/** Already an explanation or a table description: runs as it is. */
const DESCRIBES = /^\s*(explain|describe|desc)\b/i;

/**
 * `EXPLAIN` plus the statement. `ANALYZE` is never added: `EXPLAIN ANALYZE` runs the statement,
 * which "Explain" must not do.
 */
function explain(statement: string): string | null {
  const sql = statement.trim().replace(/[;\s]+$/, "");
  if (DESCRIBES.test(sql)) return sql;
  return EXPLAINABLE.test(sql) ? `EXPLAIN ${sql}` : null;
}

/** MySQL: statements split on `;`, run on one connection (the one the tab keeps, when it keeps its session), in pages. */
export const mysqlRunner: EngineRunner = {
  scripts: true,
  statementAt,
  split: splitSql,
  delimiterAt,
  sessionBound: dependsOnSession,
  explain,
  selects: usedDb,
  run: ({ connId, db, keep, resumed }, requestId, statements, options) =>
    api.mysqlRunScript(connId, requestId, statements, db, options, {
      schema: null,
      keep: keep ?? null,
      resumed: resumed === true,
    }),
  cancel: (connId, requestId) => api.cancelQuery(connId, requestId),
  count: ({ connId, db, keep, resumed }, statement) =>
    api.mysqlCountResult(connId, statement, db, {
      schema: null,
      keep: keep ?? null,
      resumed: resumed === true,
    }),
  session: {
    end: api.mysqlEndSession,
    finish: api.mysqlFinishSession,
  },
};
