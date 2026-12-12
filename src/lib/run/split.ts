import type { Range } from "./types";

// Cuts SQL text into statements the way the `mysql` client does (the same rules as the Rust
// restore splitter in db/mysql_dump/splitter.rs, but keeping offsets into the text, which the
// editor needs to highlight a statement and to run the one under the cursor).

/** A `DELIMITER xx` line: the new delimiter is its first word. */
const DELIMITER_LINE = /[ \t]*delimiter[ \t]+(\S+)[^\n]*/iy;

/**
 * The statements of `text`: from the first character that is not whitespace or a comment to the
 * last one before the delimiter (comments inside stay). Offsets are UTF-16 indexes, so they match
 * Monaco's. Handles quoted strings and identifiers (backslash escapes and doubled quotes inside),
 * `-- ` and `#` comments, block comments (the executable forms that open with `!` or `+` are
 * code, not comments), and `DELIMITER` lines between statements.
 */
export const splitSql = (text: string, delimiter = ";") =>
  scan(text, delimiter).ranges;

/** The delimiter in force at `offset`: what the last `DELIMITER` line before it set, else `;`. */
export const delimiterAt = (text: string, offset: number) =>
  scan(text.slice(0, offset), ";").delimiter;

function scan(text: string, initial: string) {
  const out: Range[] = [];
  const n = text.length;
  let delimiter = initial;
  // The current statement: -1 until its first significant character.
  let start = -1;
  let end = 0;
  let i = 0;
  const mark = (from: number, to: number) => {
    if (start < 0) start = from;
    end = to;
  };
  const finish = () => {
    if (start >= 0) out.push({ start, end });
    start = -1;
  };
  const lineEnd = (from: number) => {
    const at = text.indexOf("\n", from);
    return at < 0 ? n : at;
  };

  while (i < n) {
    if (start < 0 && (i === 0 || text[i - 1] === "\n")) {
      DELIMITER_LINE.lastIndex = i;
      const m = DELIMITER_LINE.exec(text);
      if (m) {
        delimiter = m[1];
        i += m[0].length;
        continue;
      }
    }
    if (text.startsWith(delimiter, i)) {
      finish();
      i += delimiter.length;
      continue;
    }
    const c = text[i];
    if (c === "'" || c === '"' || c === "`") {
      let j = i + 1;
      while (j < n) {
        if (text[j] === "\\" && c !== "`") {
          j += 2;
        } else if (text[j] === c) {
          j++;
          // A doubled quote stays inside the literal.
          if (text[j] !== c) break;
          j++;
        } else {
          j++;
        }
      }
      mark(i, Math.min(j, n));
      i = Math.min(j, n);
    } else if (c === "#") {
      i = lineEnd(i);
    } else if (c === "-" && text[i + 1] === "-" && dashEnds(text[i + 2])) {
      // `--` starts a comment only when whitespace (or the end) follows.
      i = lineEnd(i);
    } else if (c === "/" && text[i + 1] === "*") {
      const close = text.indexOf("*/", i + 2);
      const j = close < 0 ? n : close + 2;
      // `/*! … */` and `/*+ … */` are acted on by the server; other comments are not code.
      if (text[i + 2] === "!" || text[i + 2] === "+") mark(i, j);
      i = j;
    } else {
      if (!/\s/.test(c)) mark(i, i + 1);
      i++;
    }
  }
  finish();
  return { ranges: out, delimiter };
}

// The server's lexer takes an ASCII space or control character (DEL included) after `--`, not a
// Unicode space such as U+00A0.
const dashEnds = (c: string | undefined) =>
  c === undefined || c.charCodeAt(0) <= 32 || c.charCodeAt(0) === 127;

/**
 * The statement the caret at `offset` belongs to: the last one that starts at or before it, so a
 * caret in the blank lines or comments after a statement still means that statement, and one
 * before the first statement means the first. `null` when the text has none.
 */
export function statementIn(ranges: Range[], offset: number): Range | null {
  let found: Range | null = ranges[0] ?? null;
  for (const r of ranges) {
    if (r.start > offset) break;
    found = r;
  }
  return found;
}

export const statementAt = (text: string, offset: number) =>
  statementIn(splitSql(text), offset);

/**
 * Where SQLite's `sqlite3_complete` is in a statement: a `CREATE [TEMP] TRIGGER` (`trigger`) runs on
 * past its body's `;` to the `END` that follows one of them (`semi` → `end`) and the `;` after it.
 */
type TriggerState =
  | "start"
  | "normal"
  | "explain"
  | "create"
  | "trigger"
  | "semi"
  | "end";

/** The state after a word (`null`: any other token) that is not `;`; see `TriggerState`. */
function afterToken(state: TriggerState, word: string | null): TriggerState {
  switch (state) {
    case "start":
      return word === "EXPLAIN"
        ? "explain"
        : word === "CREATE"
          ? "create"
          : "normal";
    // `EXPLAIN QUERY PLAN CREATE TRIGGER …` is still a trigger.
    case "explain":
      return word === "CREATE"
        ? "create"
        : word === null
          ? "explain"
          : "normal";
    case "create":
      return word === "TEMP" || word === "TEMPORARY"
        ? "create"
        : word === "TRIGGER"
          ? "trigger"
          : "normal";
    case "semi":
      return word === "END" ? "end" : "trigger";
    case "end":
      return "trigger";
    default:
      return state;
  }
}

const TRIGGER_WORDS = new Set([
  "EXPLAIN",
  "CREATE",
  "TEMP",
  "TEMPORARY",
  "TRIGGER",
  "END",
]);
const SQLITE_WORD = /[\p{L}\p{N}_$]/u;

/**
 * The statements of SQLite text, cut where the sqlite3 shell cuts them: on `;` outside `'…'`, `"…"`,
 * `` `…` ``, `[…]`, `--` and block comments (`#` is no comment, and there is no DELIMITER). A
 * `CREATE TRIGGER … BEGIN … END` is one statement: its body's `;` do not cut it, and neither does a
 * `CASE … END` inside the body, since only an `END` right after a `;` closes it. Offsets as `splitSql`.
 */
export function splitSqlite(text: string): Range[] {
  const out: Range[] = [];
  const n = text.length;
  let start = -1;
  let end = 0;
  let state: TriggerState = "start";
  let i = 0;
  while (i < n) {
    const c = text[i];
    if (c === ";") {
      if (state === "trigger" || state === "semi") {
        state = "semi";
        end = i + 1;
      } else {
        if (start >= 0) out.push({ start, end });
        start = -1;
        state = "start";
      }
      i++;
    } else if (c === "-" && text[i + 1] === "-") {
      const at = text.indexOf("\n", i);
      i = at < 0 ? n : at;
    } else if (c === "/" && text[i + 1] === "*") {
      const close = text.indexOf("*/", i + 2);
      i = close < 0 ? n : close + 2;
    } else if (/\s/.test(c)) {
      i++;
    } else {
      let j = i + 1;
      let word: string | null = null;
      if (c === "'" || c === '"' || c === "`" || c === "[") {
        const close = c === "[" ? "]" : c;
        // A doubled quote stays inside; there are no backslash escapes.
        let at = text.indexOf(close, j);
        while (at >= 0 && c !== "[" && text[at + 1] === close) {
          at = text.indexOf(close, at + 2);
        }
        j = at < 0 ? n : at + 1;
      } else if (SQLITE_WORD.test(c)) {
        while (j < n && SQLITE_WORD.test(text[j])) j++;
        const upper = text.slice(i, j).toUpperCase();
        if (TRIGGER_WORDS.has(upper)) word = upper;
      }
      state = afterToken(state, word);
      if (start < 0) start = i;
      end = j;
      i = j;
    }
  }
  if (start >= 0) out.push({ start, end });
  return out;
}

export const sqliteStatementAt = (text: string, offset: number) =>
  statementIn(splitSqlite(text), offset);

/** Where a PostgreSQL block comment that opens at `i` ends, past its `*\/`; they nest. -1 when it never closes. */
export function pgCommentEnd(text: string, i: number): number {
  let depth = 0;
  for (let j = i; j < text.length - 1; j++) {
    if (text[j] === "/" && text[j + 1] === "*") {
      depth++;
      j++;
    } else if (text[j] === "*" && text[j + 1] === "/") {
      j++;
      if (--depth === 0) return j + 1;
    }
  }
  return -1;
}

const DOLLAR_TAG = /\$(?:[\p{L}_][\p{L}\p{N}_]*)?\$/uy;

/** The `$$` or `$tag$` a PostgreSQL dollar quote opens with at `i`; null for any other `$` (`$1`). */
export function dollarTag(text: string, i: number): string | null {
  DOLLAR_TAG.lastIndex = i;
  return DOLLAR_TAG.exec(text)?.[0] ?? null;
}

/** Past the quote `q` that closes a literal whose text starts at `from`: a doubled quote stays inside, and with `escapes` so does a backslashed character. The text's end when none closes it. */
function quoteEnd(text: string, from: number, q: string, escapes: boolean) {
  let j = from;
  while (j < text.length) {
    if (escapes && text[j] === "\\") j += 2;
    else if (text[j] !== q) j++;
    else if (text[j + 1] === q) j += 2;
    else return j + 1;
  }
  return text.length;
}

const PG_WORD = /[\p{L}\p{N}_$]/u;
/** psql's sign of a routine whose `BEGIN ATOMIC … END` body holds `;`. */
const ROUTINE = /^CREATE (OR REPLACE )?(FUNCTION|PROCEDURE)( |$)/;

/**
 * The statements of PostgreSQL text, cut where psql cuts them: on `;` outside parentheses, `'…'`
 * (`''` inside; `E'…'` also takes backslash escapes), `"…"`, dollar quotes (`$$…$$`,
 * `$tag$…$tag$`), `--` and block comments, which nest. In `CREATE [OR REPLACE] FUNCTION|PROCEDURE`
 * a `BEGIN ATOMIC` body runs to its `END` (a `CASE … END` inside it counts too); words inside
 * parentheses are left out, so a parameter named `begin` opens no body. A psql meta-command (`\dt`)
 * at the start of a statement is its line, so the server's refusal names it alone. Offsets as
 * `splitSql`.
 */
export function splitPostgres(text: string): Range[] {
  const out: Range[] = [];
  const n = text.length;
  let start = -1;
  let end = 0;
  // The statement's first words, the BEGIN/CASE blocks open in a routine's body, and the open
  // parentheses (a rule's `DO (…; …)` holds `;` too).
  let head: string[] = [];
  let routine = false;
  let depth = 0;
  let parens = 0;
  const finish = () => {
    if (start >= 0) out.push({ start, end });
    start = -1;
    head = [];
    routine = false;
    depth = 0;
    parens = 0;
  };
  let i = 0;
  while (i < n) {
    const c = text[i];
    if (c === ";" && depth === 0 && parens === 0) {
      finish();
      i++;
    } else if (/\s/.test(c)) {
      i++;
    } else if (c === "-" && text[i + 1] === "-") {
      const at = text.indexOf("\n", i);
      i = at < 0 ? n : at;
    } else if (c === "/" && text[i + 1] === "*") {
      const close = pgCommentEnd(text, i);
      i = close < 0 ? n : close;
    } else if (c === "\\" && start < 0) {
      const at = text.indexOf("\n", i);
      const line = at < 0 ? n : at;
      start = i;
      end = i + text.slice(i, line).trimEnd().length;
      finish();
      i = line;
    } else {
      let j = i + 1;
      let word: string | null = null;
      const tag = c === "$" ? dollarTag(text, i) : null;
      if (c === "(") {
        parens++;
      } else if (c === ")") {
        if (parens > 0) parens--;
      } else if (c === "'" || c === '"') {
        j = quoteEnd(text, j, c, false);
      } else if (tag) {
        const close = text.indexOf(tag, i + tag.length);
        j = close < 0 ? n : close + tag.length;
      } else if (PG_WORD.test(c)) {
        while (j < n && PG_WORD.test(text[j])) j++;
        if ((c === "E" || c === "e") && j === i + 1 && text[j] === "'") {
          j = quoteEnd(text, j + 1, "'", true);
        } else {
          word = text.slice(i, j).toUpperCase();
        }
      }
      if (word !== null) {
        if (head.length < 4) {
          head.push(word);
          routine = ROUTINE.test(head.join(" "));
        }
        if (routine && parens === 0) {
          if (word === "BEGIN") depth++;
          else if (word === "CASE" && depth > 0) depth++;
          else if (word === "END" && depth > 0) depth--;
        }
      }
      if (start < 0) start = i;
      end = j;
      i = j;
    }
  }
  finish();
  return out;
}

export const postgresStatementAt = (text: string, offset: number) =>
  statementIn(splitPostgres(text), offset);

/** The database a `USE db` statement switches to (backticks allowed); `null` for any other statement. */
export function usedDb(statement: string): string | null {
  const m = /^use\s+(?:`((?:[^`]|``)+)`|([^\s`]+))$/i.exec(statement);
  if (!m) return null;
  return m[1] !== undefined ? m[1].replace(/``/g, "`") : m[2];
}
