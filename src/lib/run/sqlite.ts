import { api } from "../api";
import { splitSqlite, sqliteStatementAt } from "./split";
import type { EngineRunner } from "./types";

/** Already a plan or the bytecode listing: runs as it is. */
const EXPLAINED = /^\s*explain\b/i;

/** SQLite: statements split on `;` (a trigger body stays whole), run one after another on one connection, in pages. */
export const sqliteRunner: EngineRunner = {
  scripts: true,
  statementAt: sqliteStatementAt,
  split: splitSqlite,
  explain: (statement) =>
    EXPLAINED.test(statement) ? statement : `EXPLAIN QUERY PLAN ${statement}`,
  run: ({ connId, db }, requestId, statements, options) =>
    api.executeScript(connId, requestId, statements, db, options),
  cancel: (connId, requestId) => api.cancelQuery(connId, requestId),
  count: ({ connId, db }, statement) =>
    api.sqliteCountResult(connId, statement, db),
};
