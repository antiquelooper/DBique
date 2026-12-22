/** `sql` without comments and with the inside of quoted text emptied: a `@` in a string is no variable. */
const code = (sql: string) =>
  sql.replace(
    /'(?:[^'\\]|\\[\s\S]|'')*'|"(?:[^"\\]|\\[\s\S]|"")*"|`[^`]*`|\/\*[\s\S]*?\*\/|--(?=\s|$).*|#.*/g,
    (m) => (/^['"`]/.test(m) ? m[0] + m[0] : " "),
  );

/** `@name`, not `@@system`, and not the `@` of `'user'@'host'` or `user@host`. */
const USER_VARIABLE = /(?<![\w@$'"`])@(?!@)[\w$.'"`]/;
/** What a later statement can depend on without naming it. */
const LEAVES_STATE = /^\s*(create\s+temporary\s+table|prepare)\b/i;

/**
 * Whether the result of `statements[index]` needs the session its script ran in: it reads a user
 * variable, or an earlier statement made a temporary table or a prepared statement. Fetching
 * another page, counting or exporting it runs the statement on a fresh connection, where that is gone
 * (a tab that keeps its session runs it on that one instead, and does not ask).
 * The first statement of a run starts a fresh session either way.
 */
export function dependsOnSession(statements: string[], index: number) {
  return (
    index > 0 &&
    (USER_VARIABLE.test(code(statements[index])) ||
      statements.slice(0, index).some((s) => LEAVES_STATE.test(code(s))))
  );
}
