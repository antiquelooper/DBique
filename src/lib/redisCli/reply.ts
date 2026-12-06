import type { QueryResult, Reply } from "../types";

// Printing a reply the way redis-cli does: `(integer) 3`, `(nil)`,
// `1) "a"`, nested arrays indented under their index, RESP3 maps as `1# "k" => "v"` and sets as
// `1~ "m"`. The result is data, not text, so the transcript can colour it and make strings
// double-clickable.

export type Tone = "nil" | "num" | "err" | "status" | "dim";

export interface Seg {
  text: string;
  tone?: Tone;
  /** A string that may name a key: double-clicking it opens that key. */
  key?: string;
}

export type Line = Seg[];

/** Short text on one line can name a key; long and multi-line values cannot. */
export const isKeyName = (v: unknown): v is string =>
  typeof v === "string" && v.length > 0 && v.length <= 200 && !v.includes("\n");

const ESCAPES: Record<string, string> = {
  "\\": "\\\\",
  '"': '\\"',
  "\n": "\\n",
  "\r": "\\r",
  "\t": "\\t",
  "\x07": "\\a",
  "\b": "\\b",
};

/** redis-cli's quoting of text: control characters escaped, readable text (Korean too) untouched. */
export function escapeText(v: string): string {
  let out = "";
  for (const c of v) {
    const code = c.codePointAt(0) ?? 0;
    if (c in ESCAPES) out += ESCAPES[c];
    else if (code < 0x20 || code === 0x7f)
      out += `\\x${code.toString(16).padStart(2, "0")}`;
    else out += c;
  }
  return out;
}

const dim = (text: string): Seg => ({ text, tone: "dim" });

function scalar(r: Exclude<Reply, { t: "array" | "set" | "map" }>): Line {
  switch (r.t) {
    case "nil":
      return [{ text: "(nil)", tone: "nil" }];
    case "int":
      return [{ text: `(integer) ${r.v}`, tone: "num" }];
    case "double":
      return [{ text: `(double) ${r.v}`, tone: "num" }];
    case "bool":
      return [{ text: `(${r.v})`, tone: "num" }];
    case "big":
      return [{ text: `(big number) ${r.v}`, tone: "num" }];
    case "status":
      return [{ text: r.v, tone: "status" }];
    case "error":
      return [{ text: `(error) ${r.v}`, tone: "err" }];
    case "bulk": {
      const body = r.bin ? r.v : escapeText(r.v);
      const line: Line = [
        { text: `"${body}"`, key: !r.bin && isKeyName(r.v) ? r.v : undefined },
      ];
      if (r.cut !== undefined) line.push(dim(` … [${r.cut} bytes]`));
      return line;
    }
  }
}

const EMPTY = {
  array: "(empty array)",
  set: "(empty set)",
  map: "(empty hash)",
} as const;
const MARK = { array: ")", set: "~", map: "#" } as const;

/**
 * Lines of `r`. The first line has no indent (a nested reply continues its parent's line, as
 * `1) 1) "a"`); the others carry theirs. `limit` cuts the elements of the top-level collection.
 */
function fmt(
  r: Reply,
  indent: number,
  limit = Number.POSITIVE_INFINITY,
): { lines: Line[]; hidden: number } {
  if (r.t !== "array" && r.t !== "set" && r.t !== "map") {
    return { lines: [scalar(r)], hidden: 0 };
  }
  const total = r.v.length;
  if (total === 0) return { lines: [[dim(EMPTY[r.t])]], hidden: 0 };
  const shown = Math.min(total, limit);
  const width = String(total).length;
  const lines: Line[] = [];
  for (let i = 0; i < shown; i++) {
    const prefix = `${String(i + 1).padStart(width)}${MARK[r.t]} `;
    const inner = indent + prefix.length;
    let entry: Line[];
    if (r.t === "map") {
      const [k, v] = r.v[i];
      const key = fmt(k, inner).lines;
      const value = fmt(v, inner).lines;
      const last = key[key.length - 1];
      entry = [
        ...key.slice(0, -1),
        [...last, dim(" => "), ...value[0]],
        ...value.slice(1),
      ];
    } else {
      entry = fmt(r.v[i], inner).lines;
    }
    const [first, ...rest] = entry;
    lines.push([dim((i === 0 ? "" : " ".repeat(indent)) + prefix), ...first]);
    lines.push(...rest);
  }
  return { lines, hidden: total - shown };
}

/** The lines of a reply, and how many top-level elements `limit` left out. */
export const formatReply = (reply: Reply, limit?: number) =>
  fmt(reply, 0, limit);

/** The text of lines, for copying. */
export const lineText = (lines: Line[]) =>
  lines.map((l) => l.map((s) => s.text).join("")).join("\n");

/** Top-level elements of a reply: the rows "Load more" counts. */
export const countItems = (r: Reply) =>
  r.t === "array" || r.t === "set" || r.t === "map" ? r.v.length : 1;

// --- pages ---

const identity = (r: Reply) => (r.t === "bulk" ? `b${r.v}` : JSON.stringify(r));

function merge<T>(a: T[], b: T[], union: boolean, id: (x: T) => string): T[] {
  if (!union) return [...a, ...b];
  const seen = new Set(a.map(id));
  const out = [...a];
  for (const x of b) {
    const k = id(x);
    if (!seen.has(k)) {
      seen.add(k);
      out.push(x);
    }
  }
  return out;
}

/**
 * `next`'s elements after `prev`'s (the page "Load more" fetched); `union` skips the ones already
 * there, since SCAN may return an element twice. A reply of another shape replaces `prev`.
 */
export function appendReply(prev: Reply, next: Reply, union: boolean): Reply {
  if (prev.t === "array" && next.t === "array") {
    return { t: "array", v: merge(prev.v, next.v, union, identity) };
  }
  if (prev.t === "set" && next.t === "set") {
    return { t: "set", v: merge(prev.v, next.v, union, identity) };
  }
  if (prev.t === "map" && next.t === "map") {
    return {
      t: "map",
      v: merge(prev.v, next.v, union, ([k]) => identity(k)),
    };
  }
  return next;
}

// --- table ---

const SCANS = new Set(["SCAN", "SSCAN", "HSCAN", "ZSCAN"]);

/**
 * What "Show as table" shows of a reply to `line`: a SCAN-family reply `[cursor, [items…]]` is its
 * items (HSCAN and ZSCAN pair them up as field/value and member/score); anything else is itself.
 */
export function tableReply(reply: Reply, line: string): Reply {
  const name = line.trim().split(/\s+/, 1)[0]?.toUpperCase() ?? "";
  if (SCANS.has(name) && reply.t === "array" && reply.v.length === 2) {
    const items = reply.v[1];
    if (items.t === "array") {
      if (name === "HSCAN" || name === "ZSCAN") {
        const pairs: [Reply, Reply][] = [];
        for (let i = 0; i + 1 < items.v.length; i += 2) {
          pairs.push([items.v[i], items.v[i + 1]]);
        }
        return { t: "map", v: pairs };
      }
      return items;
    }
  }
  return reply;
}

function cell(r: Reply): unknown {
  switch (r.t) {
    case "nil":
      return null;
    case "int": {
      const n = Number(r.v);
      return Number.isSafeInteger(n) ? n : r.v;
    }
    case "double": {
      const n = Number(r.v);
      return Number.isFinite(n) ? n : r.v;
    }
    case "error":
      return `(error) ${r.v}`;
    case "array":
    case "set":
      return r.v.map(cell);
    case "map":
      return Object.fromEntries(
        r.v.map(([k, v]) => {
          const key = cell(k);
          return [typeof key === "string" ? key : JSON.stringify(key), cell(v)];
        }),
      );
    default:
      return r.v;
  }
}

/**
 * A reply as a result grid: a map is key/value rows, a list of equal-length lists (ZRANGE
 * WITHSCORES, XRANGE) has a column per position, any other list one `value` row per element,
 * a single value one row.
 */
export function replyToResult(reply: Reply, elapsedMs = 0): QueryResult {
  let columns = ["value"];
  let rows: unknown[][];
  if (reply.t === "map") {
    columns = ["key", "value"];
    rows = reply.v.map(([k, v]) => [cell(k), cell(v)]);
  } else if (reply.t === "array" || reply.t === "set") {
    const first = reply.v[0];
    const width =
      first && (first.t === "array" || first.t === "set") ? first.v.length : 0;
    const tuples =
      width >= 2 &&
      reply.v.every(
        (x) => (x.t === "array" || x.t === "set") && x.v.length === width,
      );
    if (tuples) {
      columns = Array.from({ length: width }, (_, i) => String(i + 1));
      rows = reply.v.map((x) => (cell(x) as unknown[]).slice());
    } else {
      rows = reply.v.map((x) => [cell(x)]);
    }
  } else {
    rows = [[cell(reply)]];
  }
  return {
    columns,
    rows,
    affected: null,
    truncated: false,
    elapsedMs,
    documents: null,
    sources: null,
    paging: null,
  };
}
