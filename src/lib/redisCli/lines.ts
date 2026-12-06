import type { Range } from "../run/types";

/**
 * The commands of a pasted script: one per line, blank lines skipped. A newline inside a quoted
 * string belongs to the string, like in the server's tokenizer (double quotes honour `\"`,
 * single quotes `\'`), and an unterminated quote runs to the end. Ranges exclude the blanks
 * around a command.
 */
export function splitLines(text: string): Range[] {
  const out: Range[] = [];
  let start = 0;
  let quote: '"' | "'" | null = null;
  const flush = (end: number) => {
    let s = start;
    let e = end;
    while (s < e && /\s/.test(text[s])) s++;
    while (e > s && /\s/.test(text[e - 1])) e--;
    if (e > s) out.push({ start: s, end: e });
  };
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (quote === '"' && c === "\\") i++;
    else if (quote === "'" && c === "\\" && text[i + 1] === "'") i++;
    else if (quote !== null) {
      if (c === quote) quote = null;
    } else if (c === '"' || c === "'") quote = c;
    else if (c === "\n") {
      flush(i);
      start = i + 1;
    }
  }
  flush(text.length);
  return out;
}

/**
 * The command the caret at `offset` belongs to: the last one that starts at or before it, else the
 * first. `null` when the text holds none.
 */
export function lineAt(text: string, offset: number): Range | null {
  const all = splitLines(text);
  let at: Range | null = all[0] ?? null;
  for (const r of all) if (r.start <= offset) at = r;
  return at;
}

/** The text of each command in `text`. */
export const commandsOf = (text: string): string[] =>
  splitLines(text).map((r) => text.slice(r.start, r.end));
