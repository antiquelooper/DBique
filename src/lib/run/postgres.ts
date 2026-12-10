import { api } from "../api";
import { postgresStatementAt, splitPostgres } from "./split";
import type { EngineRunner } from "./types";

/** Already a plan: runs as it is. */
const EXPLAINED = /^\s*explain\b/i;

/** PostgreSQL: statements split as psql does, run one after another on one connection of the tab's database, in pages. */
export const postgresRunner: EngineRunner = {
  scripts: true,
  statementAt: postgresStatementAt,
  split: splitPostgres,
  // Never `ANALYZE`: that runs the statement, which Explain must not do.
  explain: (statement) =>
    EXPLAINED.test(statement) ? statement : `EXPLAIN ${statement}`,
  run: ({ connId, db }, requestId, statements, options) =>
    api.executeScript(connId, requestId, statements, db, options),
  cancel: (connId, requestId) => api.cancelQuery(connId, requestId),
  count: ({ connId, db }, statement) =>
    api.postgresCountResult(connId, statement, db),
};
