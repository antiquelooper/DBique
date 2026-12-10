import type { Kind } from "../types.ts";

const SQL_DDL =
  /^\s*(?:(?:--|#)[^\n]*\n\s*|\/\*[\s\S]*?\*\/\s*)*(create|alter|drop|rename|truncate)\b/i;
const MONGO_DDL =
  /["'](?:create|drop|dropDatabase|renameCollection|createIndexes)["']\s*:|\.(?:drop|dropDatabase|createCollection|renameCollection)\s*\(/;

/** Does the statement change tables, collections or databases (so names must be fetched again)? */
export function changesSchema(kind: Kind, statement: string): boolean {
  if (kind === "mongodb") return MONGO_DDL.test(statement);
  return kind !== "redis" && SQL_DDL.test(statement);
}
