import { api } from "../api";
import { mongoExplain, mongoStatementAt, splitMongo } from "./mongoText";
import type { EngineRunner } from "./types";

/**
 * MongoDB (-07): mongo shell statements or JSON command documents, each read by
 * the backend into a command, run one after another, and find/aggregate results fetched a page
 * at a time. Stop kills the running operation by the request id it was tagged with.
 */
export const mongoRunner: EngineRunner = {
  scripts: true,
  statementAt: mongoStatementAt,
  split: splitMongo,
  explain: mongoExplain,
  run: ({ connId, db }, requestId, statements, options) =>
    api.executeScript(connId, requestId, statements, db, options),
  cancel: (connId, requestId) => api.cancelQuery(connId, requestId),
};
