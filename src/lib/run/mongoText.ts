import { statementIn } from "./split.ts";
import type { Range } from "./types";

// MongoDB editor text: where its statements end, and how to explain one. The backend
// reads each statement (src-tauri/src/db/mongo_shell.rs); nothing here parses it. The rules are the
// editor's, not the parser's: a statement ends at a `;` or at a blank line outside brackets,
// strings, comments and regular expressions. A JSON command document is one statement: it ends
// at its closing brace, blank lines inside it included.

/** A `/` after one of these starts a regular expression: it cannot be a division, which is not supported. */
const BEFORE_REGEX: Record<string, true> = {
  "": true,
  "(": true,
  "[": true,
  "{": true,
  ",": true,
  ":": true,
};

/**
 * The statements of `text`: from the first character that is not whitespace or a comment to the
 * last one before the separator (comments inside stay). Offsets are UTF-16 indexes, so they match
 * Monaco's. A text of only comments has none.
 */
export function splitMongo(text: string): Range[] {
  const out: Range[] = [];
  const n = text.length;
  let depth = 0;
  // The current statement: -1 until its first significant character.
  let start = -1;
  let end = 0;
  let json = false;
  // The last significant character, to tell a regular expression from a comment or division.
  let prev = "";
  let i = 0;

  const mark = (from: number, to: number, last: string) => {
    if (start < 0) {
      start = from;
      json = last === "{";
    }
    end = to;
    prev = last;
  };
  const finish = () => {
    if (start >= 0) out.push({ start, end });
    start = -1;
    depth = 0;
    json = false;
    prev = "";
  };
  /** The end of the quoted text that opens at `from`. A quote is closed by the same quote, or, for ' and ", by the line end. */
  const quoted = (from: number) => {
    const q = text[from];
    let j = from + 1;
    while (j < n) {
      const c = text[j];
      if (c === "\\") j += 2;
      else if (c === q) return j + 1;
      else if (c === "\n" && q !== "`") return j;
      else j++;
    }
    return n;
  };
  const regex = (from: number) => {
    let j = from + 1;
    let inClass = false;
    while (j < n) {
      const c = text[j];
      if (c === "\\") j += 2;
      else if (c === "\n") return j;
      else if (c === "[") {
        inClass = true;
        j++;
      } else if (c === "]") {
        inClass = false;
        j++;
      } else if (c === "/" && !inClass) {
        j++;
        while (j < n && /[a-z]/i.test(text[j])) j++;
        return j;
      } else j++;
    }
    return n;
  };

  while (i < n) {
    const c = text[i];
    if (c === "\n") {
      // A blank line ends a statement that is not inside brackets.
      let j = i + 1;
      while (j < n && (text[j] === " " || text[j] === "\t" || text[j] === "\r"))
        j++;
      if (depth === 0 && (j >= n || text[j] === "\n")) finish();
      i++;
    } else if (/\s/.test(c)) {
      i++;
    } else if (c === "/" && text[i + 1] === "/") {
      const eol = text.indexOf("\n", i);
      i = eol < 0 ? n : eol;
    } else if (c === "/" && text[i + 1] === "*") {
      const close = text.indexOf("*/", i + 2);
      i = close < 0 ? n : close + 2;
    } else if (c === "'" || c === '"' || c === "`") {
      const stop = quoted(i);
      mark(i, stop, c);
      i = stop;
    } else if (c === "/" && BEFORE_REGEX[prev] === true) {
      const stop = regex(i);
      mark(i, stop, "/");
      i = stop;
    } else if (c === ";" && depth === 0) {
      finish();
      i++;
    } else {
      mark(i, i + 1, c);
      if (c === "(" || c === "[" || c === "{") depth++;
      else if (c === ")" || c === "]" || c === "}") {
        depth = Math.max(0, depth - 1);
        if (json && depth === 0) finish();
      }
      i++;
    }
  }
  finish();
  return out;
}

/**
 * The statement the caret at `offset` belongs to: the last one that starts at or before it, so a
 * caret in the blank lines after a statement still means that statement, and one before the first
 * means the first. `null` when the text has none.
 */
export const mongoStatementAt = (text: string, offset: number) =>
  statementIn(splitMongo(text), offset);

/** A JSON command document that `explain` takes: `{"find": …}`, `{"aggregate": …}`, `{"count": …}`, `{"distinct": …}`. */
const JSON_EXPLAINABLE = /^\{\s*["']?(find|aggregate|count|distinct)["']?\s*:/;
/** Already an explanation: runs as it is. */
const JSON_EXPLAIN = /^\{\s*["']?explain["']?\s*:/;
const SHELL_EXPLAIN = /\.\s*explain\s*\(/;
const SHELL_EXPLAINABLE =
  /^db\b[\s\S]*?\.\s*(find|aggregate|countDocuments|estimatedDocumentCount|distinct)\s*\(/;

/**
 * The statement explained, with the statistics the winning plan ran with: `.explain(…)` after a
 * shell statement, `{"explain": …}` around a JSON command. `null` when it is not a find,
 * aggregate, count or distinct. Anything else the shell text holds is refused by the backend,
 * and `explain` itself never changes data.
 */
export function mongoExplain(statement: string): string | null {
  const text = statement.trim().replace(/[;\s]+$/, "");
  if (text.startsWith("{")) {
    if (JSON_EXPLAIN.test(text)) return text;
    return JSON_EXPLAINABLE.test(text)
      ? `{"explain": ${text}, "verbosity": "executionStats"}`
      : null;
  }
  if (SHELL_EXPLAIN.test(text)) return text;
  return SHELL_EXPLAINABLE.test(text)
    ? `${text}.explain("executionStats")`
    : null;
}
