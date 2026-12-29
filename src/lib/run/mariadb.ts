import { mysqlRunner } from "./mysql";
import type { EngineRunner } from "./types";

/**
 * `ANALYZE` plus the statement: MariaDB runs it and answers with the plan it took and the rows it
 * read, not the statement's rows. Only for statements that read, since the others would write.
 */
export function analyze(statement: string): string | null {
  const sql = statement.trim().replace(/[;\s]+$/, "");
  if (/^analyze\b/i.test(sql)) return sql;
  if (/^with\b/i.test(sql) && /\b(update|delete)\b/i.test(sql)) return null;
  return /^[(\s]*(select|with|table|values)\b/i.test(sql)
    ? `ANALYZE ${sql}`
    : null;
}

/** MariaDB: runs like MySQL, and can show the plan a query really took. */
export const mariadbRunner: EngineRunner = { ...mysqlRunner, analyze };
