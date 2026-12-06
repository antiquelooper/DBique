import type { CliOutput, QueryResult, Reply } from "../types";
import { appendReply } from "./reply.ts";

/** Entries the transcript keeps; older ones scroll away for good. */
export const MAX_ENTRIES = 200;
/** Top-level elements a reply shows before it collapses. */
export const COLLAPSE = 100;

/** The pages of one command that show as one reply (or, for a SCAN typed as is, one reply each). */
export interface Part {
  reply: Reply;
  /** What was sent, one command line per page, when that differs from the typed line. */
  executed: string[];
  truncated: boolean;
}

/** One command of the transcript with what it printed. */
export interface Entry {
  id: number;
  line: string;
  /** The database it ran in: the prompt it was typed at. */
  db: string;
  state: "running" | "done" | "error";
  parts: Part[];
  /** Cursor of the next page; null when the command has no more. */
  more: string | null;
  /** A page is being fetched. */
  loading: boolean;
  error?: string;
  /** All elements show, not the first `COLLAPSE`. */
  expanded: boolean;
  /** The reply shows as a result grid. */
  table: boolean;
  elapsedMs: number;
  /** Rows an outside run produced (an AI Run card): shown as the grid only. */
  result?: QueryResult;
  /** A line of the CLI's own, printed without a prompt (the lines skipped after an error). */
  note?: string;
}

export const blank = (id: number, line: string, db: string): Entry => ({
  id,
  line,
  db,
  state: "running",
  parts: [],
  more: null,
  loading: false,
  expanded: false,
  table: false,
  elapsedMs: 0,
});

/** A line the CLI prints by itself. */
export const noteEntry = (id: number, text: string): Entry => ({
  ...blank(id, "", ""),
  state: "done",
  note: text,
});

/** `entry` with the page the server returned: after the last one when `join` says so. */
export function addPage(entry: Entry, out: CliOutput): Entry {
  const last = entry.parts[entry.parts.length - 1];
  const executed = out.executed ? [out.executed] : [];
  const parts =
    out.join === "alone" || !last
      ? [
          ...entry.parts,
          { reply: out.reply, executed, truncated: out.truncated },
        ]
      : [
          ...entry.parts.slice(0, -1),
          {
            reply: appendReply(last.reply, out.reply, out.join === "union"),
            executed: [...last.executed, ...executed],
            truncated: last.truncated || out.truncated,
          },
        ];
  return {
    ...entry,
    state: "done",
    parts,
    more: out.more,
    loading: false,
    elapsedMs: entry.elapsedMs + out.elapsedMs,
  };
}

/** The grey line under a command: what was sent, first and last when a reply took many pages. */
export function executedNote(executed: readonly string[]): string | null {
  if (executed.length === 0) return null;
  if (executed.length === 1) return `→ ${executed[0]}`;
  return `→ ${executed[0]} … ${executed[executed.length - 1]} (${executed.length})`;
}

/** `entries` with `entry` added, the oldest dropped past `MAX_ENTRIES`. */
export const pushEntry = (entries: Entry[], entry: Entry): Entry[] =>
  [...entries, entry].slice(-MAX_ENTRIES);

export const patchEntry = (
  entries: Entry[],
  id: number,
  change: (e: Entry) => Entry,
): Entry[] => entries.map((e) => (e.id === id ? change(e) : e));

/** `clear` (and Ctrl+L) is the CLI's own: it never reaches the server. */
export const isClear = (line: string) => /^\s*clear\s*$/i.test(line);
