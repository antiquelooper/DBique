import { api } from "../api";
import { splitSqlite, sqliteStatementAt } from "./split";
import type { EngineRunner } from "./types";

/** Already a plan or the bytecode listing: runs as it is. */
const EXPLAINED = /^\s*explain\b/i;

/** SQLite: statements split on `;` (a trigger body stays whole), run one after another on one connection (the one the tab keeps, when it keeps its session), in pages. */
export const sqliteRunner: EngineRunner = {
  scripts: true,
  statementAt: sqliteStatementAt,
  split: splitSqlite,
  explain: (statement) =>
    EXPLAINED.test(statement) ? statement : `EXPLAIN QUERY PLAN ${statement}`,
  run: ({ connId, keep, resumed }, requestId, statements, options) =>
    api.sqliteRunScript(connId, requestId, statements, options, {
      schema: null,
      keep: keep ?? null,
      resumed: resumed === true,
    }),
  cancel: (connId, requestId) => api.cancelQuery(connId, requestId),
  count: ({ connId, db, keep, resumed }, statement) =>
    api.sqliteCountResult(connId, statement, db, {
      schema: null,
      keep: keep ?? null,
      resumed: resumed === true,
    }),
  session: {
    end: api.sqliteEndSession,
    finish: api.sqliteFinishSession,
  },
};
