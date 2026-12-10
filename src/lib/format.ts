import js from "js-beautify/js/src/javascript/index.js";
import {
  type DialectOptions,
  formatDialect,
  mysql,
  sqlite,
} from "sql-formatter";

export type Formatted =
  | { text: string }
  /** The formatter's reason, one line. */
  | { error: string }
  /** sql-formatter does not know DELIMITER lines and would break the statements they end. */
  | { delimiter: true };

const DELIMITER_LINE = /^[ \t]*delimiter[ \t]/im;

// sql-formatter also lists these operators as functions, and leaves a function name with no
// `(` after it in the case it was typed in. Taken off the list they are keywords, so upper case.
const OPERATORS = [
  "IS",
  "IS NOT",
  "IS NULL",
  "IS NOT NULL",
  "LIKE",
  "GLOB",
  "REGEXP",
  "RLIKE",
  "INTERVAL",
  "DIV",
];
const withOperators = (base: DialectOptions): DialectOptions => ({
  ...base,
  tokenizerOptions: {
    ...base.tokenizerOptions,
    reservedFunctionNames: base.tokenizerOptions.reservedFunctionNames.filter(
      (name) => !OPERATORS.includes(name),
    ),
  },
});
const MYSQL = withOperators(mysql);
const SQLITE = withOperators(sqlite);

/**
 * MySQL (or SQLite) text laid out for reading: upper-case keywords, 2-space indents, a blank line
 * between statements. Anything but `text` means the caller leaves the text as it is.
 */
export function formatSql(sql: string, isSqlite = false): Formatted {
  // SQLite has no DELIMITER: such a line is the user's own text, which the parser reports.
  if (!isSqlite && DELIMITER_LINE.test(sql)) return { delimiter: true };
  try {
    return {
      // formatDialect, not format({ language }): the bundle then carries only these grammars.
      text: formatDialect(sql, {
        dialect: isSqlite ? SQLITE : MYSQL,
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

/**
 * Mongo shell text laid out for reading: objects and arrays one key per line, 2-space indents.
 * Token-based, so half-written or shell-only lines (`use db`, `show dbs`) pass through as they are.
 * Blank lines are kept but never added: in the shell editor a blank line ends a statement.
 */
export const formatMongo = (source: string): string =>
  js(source, {
    indent_size: 2,
    space_in_paren: false,
    brace_style: "collapse",
    preserve_newlines: true,
    max_preserve_newlines: 2,
  });
