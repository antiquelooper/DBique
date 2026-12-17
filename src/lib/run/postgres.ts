import { api } from "../api";
import { postgresStatementAt, splitPostgres } from "./split";
import type { EngineRunner } from "./types";

/** Already a plan: runs as it is. */
const EXPLAINED = /^\s*explain\b/i;

/** PostgreSQL: statements split as psql does, run one after another on one connection of the tab's database (the one the tab keeps, when it keeps its session), in pages. */
export const postgresRunner: EngineRunner = {
  scripts: true,
  statementAt: postgresStatementAt,
  split: splitPostgres,
  // Never `ANALYZE`: that runs the statement, which Explain must not do.
  explain: (statement) =>
    EXPLAINED.test(statement) ? statement : `EXPLAIN ${statement}`,
  run: (
    { connId, db, schema, keep, resumed },
    requestId,
    statements,
    options,
  ) =>
    api.postgresRunScript(connId, requestId, statements, db, options, {
      schema: schema ?? null,
      keep: keep ?? null,
      resumed: resumed === true,
    }),
  cancel: (connId, requestId) => api.cancelQuery(connId, requestId),
  count: ({ connId, db, schema, keep, resumed }, statement) =>
    api.postgresCountResult(connId, statement, db, {
      schema: schema ?? null,
      keep: keep ?? null,
      resumed: resumed === true,
    }),
  session: {
    end: api.postgresEndSession,
    finish: api.postgresFinishSession,
  },
};
