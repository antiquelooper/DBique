import type { EngineEditing } from "../../lib/editing";
import type { Kind } from "../../lib/types";
import { mongoEditing } from "./mongo";
import { mysqlEditing } from "./mysql";
import { postgresEditing } from "./postgres";

/** Engines whose results can be edited in place. Redis keys edit in the key view. */
export const ENGINE_EDITING: Partial<Record<Kind, EngineEditing>> = {
  mysql: mysqlEditing,
  postgres: postgresEditing,
  mongodb: mongoEditing,
};
