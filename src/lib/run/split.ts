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
export function splitSql(text: string): Range[] {
  const out: Range[] = [];
  const n = text.length;
  let delimiter = ";";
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
  return out;
}

const dashEnds = (c: string | undefined) =>
  c === undefined || /\s/.test(c) || c.charCodeAt(0) < 32;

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

/** The database a `USE db` statement switches to (backticks allowed); `null` for any other statement. */
export function usedDb(statement: string): string | null {
  const m = /^use\s+(?:`((?:[^`]|``)+)`|([^\s`]+))$/i.exec(statement);
  if (!m) return null;
  return m[1] !== undefined ? m[1].replace(/``/g, "`") : m[2];
}
