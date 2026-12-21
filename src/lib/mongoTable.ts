import type { QueryResult } from "./types";

// A MongoDB result arrives as its canonical Extended JSON documents only; the flat table the grid,
// copy and counts read is built here, the way the backend builds it (db/mongo.rs `table_rows`).

const MAX_EXACT = 2n ** 53n;
const INTEGER = /^-?\d+$/;

const isObject = (v: unknown): v is Record<string, unknown> =>
  v !== null && typeof v === "object" && !Array.isArray(v);

/** Relaxed Extended JSON, except an Int64 beyond 2^53 becomes its digits like every other engine. */
function cell(v: unknown): unknown {
  if (Array.isArray(v)) return v.map(cell);
  if (!isObject(v)) return v;
  const entries = Object.entries(v);
  if (entries.length === 1) {
    const [k, x] = entries[0];
    if (k === "$numberInt" && typeof x === "string" && INTEGER.test(x))
      return Number(x);
    if (k === "$numberLong" && typeof x === "string" && INTEGER.test(x)) {
      const n = BigInt(x);
      return n >= -MAX_EXACT && n <= MAX_EXACT ? Number(n) : x;
    }
    if (k === "$numberDouble" && typeof x === "string") {
      const n = Number(x);
      return Number.isFinite(n) ? n : v;
    }
    if (k === "$date" && isObject(x) && typeof x.$numberLong === "string") {
      const d = new Date(Number(x.$numberLong));
      // The relaxed form covers years 1970 to 9999, as RFC 3339 without trailing zero digits.
      return d.getTime() >= 0 && d.getUTCFullYear() <= 9999
        ? {
            $date: d
              .toISOString()
              .replace(/\.000Z$/, "Z")
              .replace(/(\.\d*[1-9])0+Z$/, "$1Z"),
          }
        : v;
    }
  }
  return Object.fromEntries(entries.map(([k, x]) => [k, cell(x)]));
}

/** The table of canonical `documents`: per column, the document's field; a missing one is null. */
export function mongoRows(
  columns: string[],
  documents: unknown[],
): unknown[][] {
  return documents.map((doc) => {
    const d = doc as Record<string, unknown>;
    // Own fields only: `in` would find "constructor" on any document.
    return columns.map((c) =>
      Object.prototype.propertyIsEnumerable.call(d, c) ? cell(d[c]) : null,
    );
  });
}

/** `result` with its MongoDB table filled in; other results are left as they are. */
export function withMongoRows<T extends QueryResult | null>(result: T): T {
  if (result?.documents)
    result.rows = mongoRows(result.columns, result.documents);
  return result;
}
