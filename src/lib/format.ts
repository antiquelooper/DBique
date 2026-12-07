import { formatDialect, mysql } from "sql-formatter";

export type Formatted =
  | { text: string }
  /** The formatter's reason, one line. */
  | { error: string }
  /** sql-formatter does not know DELIMITER lines and would break the statements they end. */
  | { delimiter: true };

const DELIMITER_LINE = /^[ \t]*delimiter[ \t]/im;

/**
 * MySQL text laid out for reading: upper-case keywords, 2-space indents, a blank line between
 * statements. Anything but `text` means the caller leaves the text as it is.
 */
export function formatSql(sql: string): Formatted {
  if (DELIMITER_LINE.test(sql)) return { delimiter: true };
  try {
    return {
      // formatDialect, not format({ language }): the bundle then carries only the MySQL grammar.
      text: formatDialect(sql, {
        dialect: mysql,
        keywordCase: "upper",
        tabWidth: 2,
        linesBetweenQueries: 1,
      }),
    };
  } catch (e) {
    // Parse errors go on to list the grammar rules the parser expected.
    return {
      error: (e instanceof Error ? e.message : String(e)).split("\n")[0],
    };
  }
}
