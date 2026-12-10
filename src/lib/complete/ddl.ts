import type { Kind } from "../types.ts";

const SQL_DDL =
  /^\s*(?:(?:--|#)[^\n]*\n\s*|\/\*[\s\S]*?\*\/\s*)*(create|alter|drop|rename|truncate)\b/i;
const MONGO_DDL =
  /["'](?:create|drop|dropDatabase|renameCollection|createIndexes)["']\s*:|\.(?:drop|dropDatabase|createCollection|renameCollection)\s*\(/;

/** Does the statement change tables, collections or databases (so names must be fetched again)? */
export function changesSchema(kind: Kind, statement: string): boolean {
  if (kind === "mysql" || kind === "sqlite") return SQL_DDL.test(statement);
  return kind === "mongodb" && MONGO_DDL.test(statement);
}
