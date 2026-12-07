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

/** The database a `USE db` statement switches to (backticks allowed); `null` for any other statement. */
export function usedDb(statement: string): string | null {
  const m = /^use\s+(?:`((?:[^`]|``)+)`|([^\s`]+))$/i.exec(statement);
  if (!m) return null;
  return m[1] !== undefined ? m[1].replace(/``/g, "`") : m[2];
}
