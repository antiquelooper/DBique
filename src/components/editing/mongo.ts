import { api } from "../../lib/api";
import {
  type EditContext,
  type EditSupport,
  type EditTarget,
  type EngineEditing,
  type Pending,
  REVERT,
  setCell,
  setReplaced,
} from "../../lib/editing";
import { type TextKey, t as tr } from "../../lib/i18n";
import type { MongoDocumentEdit, MongoEditReport } from "../../lib/types";
import {
  bsonTypeOf,
  hasId,
  idOf,
  pretty,
  querySource,
  relaxed,
} from "../menus/mongoQuery";

// MongoDB document editing. A cell key is a dotted path from the document root
// (`a.b.0`); every value is canonical Extended JSON, so an edit keeps the BSON type of the value
// it replaces. The backend (db/mongo_tools/edit.rs) applies the edits by `_id`.

type Doc = Record<string, unknown>;

const isObject = (v: unknown): v is Doc =>
  v !== null && typeof v === "object" && !Array.isArray(v);

/** Own enumerable property (an array index counts); `in` would find "constructor" too. */
const own = (v: object, key: string) =>
  Object.prototype.propertyIsEnumerable.call(v, key);

/** Equal as JSON text; key order counts, as it does in a stored document. */
export const sameJson = (a: unknown, b: unknown) =>
  JSON.stringify(a) === JSON.stringify(b);

// ---- Paths and documents ----

/** A field name a dotted path can address: a dot would split it, a leading `$` is an operator. */
export const addressable = (name: string) =>
  name !== "" && !name.includes(".") && !name.startsWith("$");

/** The value at a dotted path; undefined when the document has none there. */
export function getPath(doc: unknown, path: string): unknown {
  let v = doc;
  for (const key of path.split(".")) {
    if (!(Array.isArray(v) || isObject(v)) || !own(v, key)) return undefined;
    v = (v as Doc)[key];
  }
  return v;
}

function setPath(doc: unknown, keys: string[], value: unknown): unknown {
  const [key, ...rest] = keys;
  const next = rest.length ? setPath(getPath(doc, key), rest, value) : value;
  if (Array.isArray(doc)) {
    const copy = [...doc];
    copy[Number(key)] = next;
    return copy;
  }
  return { ...(doc as Doc), [key]: next };
}

function applyCells(
  doc: unknown,
  cells: ReadonlyMap<string, unknown> | undefined,
): unknown {
  let out = doc;
  for (const [path, value] of cells ?? [])
    out = setPath(out, path.split("."), value);
  return out;
}

/** What a row's document will be once the changes are applied; the stored one when there are none. */
export const effective = (doc: unknown, p: Pending, row: number): unknown =>
  applyCells(p.replaced.get(row) ?? doc, p.cells.get(row));

/** Drops every pending change of one row but its deletion. */
export function clearRow(p: Pending, row: number): Pending {
  let next = setReplaced(p, row, REVERT);
  for (const key of p.cells.get(row)?.keys() ?? [])
    next = setCell(next, row, key, REVERT);
  return next;
}

/**
 * The pending state after a row's whole document became `edited`: it replaces the stored one,
 * and the row's field edits are part of it now. Back to `stored` means no change at all.
 */
export function setDocument(
  p: Pending,
  row: number,
  stored: unknown,
  edited: unknown,
): Pending {
  const next = clearRow(p, row);
  return sameJson(edited, stored) ? next : setReplaced(next, row, edited);
}

// ---- Values ----

type Kind =
  | "string"
  | "bool"
  | "int"
  | "long"
  | "double"
  | "decimal"
  | "date"
  | "objectId";

/** The scalar types a typed text can stand for; undefined for null, containers and the rest. */
function scalarKind(v: unknown): Kind | undefined {
  if (typeof v === "string") return "string";
  if (typeof v === "boolean") return "bool";
  if (v === undefined) return undefined;
  const type = bsonTypeOf(v);
  switch (type) {
    case "int":
    case "long":
    case "double":
    case "decimal":
    case "date":
    case "objectId":
      return type;
    default:
      return undefined;
  }
}

/**
 * A scalar as text to edit: a string as is, numbers and ObjectIds as their digits, a date as ISO
 * 8601. Undefined when the value cannot be edited as one line of text.
 */
export function plainText(v: unknown): string | undefined {
  if (typeof v === "string") return /[\r\n]/.test(v) ? undefined : v;
  if (typeof v === "boolean") return String(v);
  const kind = scalarKind(v);
  if (kind === "date") {
    const d = new Date(Number(getPath(v, "$date.$numberLong")));
    const year = d.getUTCFullYear();
    // ISO text only spells years 0000 to 9999.
    return year >= 0 && year <= 9999 ? d.toISOString() : undefined;
  }
  return kind && isObject(v) ? String(Object.values(v)[0]) : undefined;
}

/** The grid shows dates, ObjectIds and decimals as their JSON wrapper; edits may keep it. */
const WRAPPED =
  /^\s*\{\s*"\$(?:oid|date|numberInt|numberLong|numberDouble|numberDecimal)"\s*:\s*"([^"\\]*)"\s*\}\s*$/;

const NUMBER = /^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/;
const DATE =
  /^(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,3}))?)?)?\s*(Z|[+-]\d{2}:?\d{2})?$/i;

/** Milliseconds since the epoch of an ISO 8601 text; a time without a zone is UTC. */
function dateMillis(text: string): number {
  const m = DATE.exec(text);
  if (m) {
    const [, y, mo, d, h = "00", mi = "00", s = "00", f = "0", zone = "Z"] = m;
    // Date.parse would roll February 30 over into March.
    const days = new Date(Date.UTC(Number(y), Number(mo), 0)).getUTCDate();
    if (Number(d) >= 1 && Number(d) <= days) {
      const offset =
        zone.toUpperCase() === "Z"
          ? "Z"
          : `${zone.slice(0, 3)}:${zone.slice(-2)}`;
      const ms = Date.parse(
        `${y}-${mo}-${d}T${h}:${mi}:${s}.${f.padEnd(3, "0")}${offset}`,
      );
      if (!Number.isNaN(ms)) return ms;
    }
  }
  throw new Error(tr("edit.badDate"));
}

function wholeNumber(text: string, bits: 32 | 64): string {
  if (!/^[+-]?\d+$/.test(text))
    throw new Error(tr("edit.notInt", { bits, text }));
  const n = BigInt(text);
  if (BigInt.asIntN(bits, n) !== n)
    throw new Error(tr("edit.intRange", { bits, n: String(n) }));
  return String(n);
}

/** A double as canonical Extended JSON spells it: a whole one keeps its ".0". */
const double = (n: number) =>
  Number.isInteger(n) && Math.abs(n) < 1e21 ? n.toFixed(1) : String(n);

/**
 * `text` as the BSON type of `original` (a canonical Extended JSON value), in canonical Extended
 * JSON. A number keeps its width and a date its precision (milliseconds); nothing is guessed:
 * text that is not of that type throws an Error that says why.
 */
export function parseLike(original: unknown, text: string): unknown {
  const kind = scalarKind(original);
  if (!kind) throw new Error(tr("edit.inJson"));
  if (kind === "string") return text;
  const t = (WRAPPED.exec(text)?.[1] ?? text).trim();
  switch (kind) {
    case "bool": {
      const b = t.toLowerCase();
      if (b === "true" || b === "false") return b === "true";
      throw new Error(tr("edit.boolOnly"));
    }
    case "int":
      return { $numberInt: wholeNumber(t, 32) };
    case "long":
      return { $numberLong: wholeNumber(t, 64) };
    case "double": {
      if (["NaN", "Infinity", "-Infinity"].includes(t))
        return { $numberDouble: t };
      const n = Number(t);
      if (!NUMBER.test(t) || !Number.isFinite(n))
        throw new Error(tr("edit.notNumber", { text: t }));
      return { $numberDouble: double(n) };
    }
    case "decimal": {
      const special = /^[+-]?(?:NaN|Infinity|Inf)$/i.test(t);
      if (!special && !NUMBER.test(t))
        throw new Error(tr("edit.notDecimal", { text: t }));
      const digits = t
        .replace(/[eE].*$/, "")
        .replace(/\D/g, "")
        .replace(/^0+/, "");
      if (digits.length > 34) throw new Error(tr("edit.decimalDigits"));
      return { $numberDecimal: t };
    }
    case "date":
      return { $date: { $numberLong: String(dateMillis(t)) } };
    case "objectId":
      if (!/^[0-9a-f]{24}$/i.test(t)) throw new Error(tr("edit.oidHex"));
      return { $oid: t.toLowerCase() };
  }
}

/** A value as the grid shows the stored one: relaxed and compact, an Int64 as its digits. */
function gridText(v: unknown): string {
  if (isObject(v) && Object.keys(v).length === 1 && "$numberLong" in v)
    return String(v.$numberLong);
  const r = relaxed(v);
  return r !== null && typeof r === "object" ? JSON.stringify(r) : String(r);
}

const isPlain = (v: unknown): v is Doc =>
  isObject(v) && !Object.keys(v)[0]?.startsWith("$");

const NUMBER_TYPES = ["int", "long", "double"];

/**
 * `edited` (canonical, parsed from text the user changed) with every untouched value back to its
 * stored BSON type: the editor shows relaxed JSON, where an Int64 or a whole Double reads as a
 * plain number. A changed number keeps the type of the one it replaces when the value fits it.
 */
export function keepTypes(stored: unknown, edited: unknown): unknown {
  if (sameJson(relaxed(stored), relaxed(edited))) return stored;
  if (Array.isArray(stored) && Array.isArray(edited))
    return edited.map((v, i) =>
      i < stored.length ? keepTypes(stored[i], v) : v,
    );
  if (isPlain(stored) && isPlain(edited)) {
    return Object.fromEntries(
      Object.entries(edited).map(([k, v]) => [
        k,
        own(stored, k) ? keepTypes(stored[k], v) : v,
      ]),
    );
  }
  if (
    isObject(edited) &&
    NUMBER_TYPES.includes(bsonTypeOf(stored)) &&
    NUMBER_TYPES.includes(bsonTypeOf(edited))
  ) {
    try {
      return parseLike(stored, String(Object.values(edited)[0]));
    } catch {
      // The value does not fit the stored type (1.5 for an Int32): keep what the user wrote.
    }
  }
  return edited;
}

// ---- Edits ----

/** One edit per changed row, in row order. A deleted row ignores its other changes. */
function editsOf(docs: readonly unknown[], p: Pending): MongoDocumentEdit[] {
  const rows = [
    ...new Set([...p.cells.keys(), ...p.replaced.keys(), ...p.deleted]),
  ].sort((a, b) => a - b);
  return rows.flatMap((row): MongoDocumentEdit[] => {
    const id = idOf(docs[row]);
    if (p.deleted.has(row)) return [{ id, delete: true }];
    const replaced = p.replaced.get(row);
    const cells = p.cells.get(row);
    if (replaced !== undefined)
      return [{ id, replace: applyCells(replaced, cells) }];
    return cells?.size ? [{ id, set: Object.fromEntries(cells) }] : [];
  });
}

/** The `update` / `delete` command that does one edit, in the app's command syntax. */
function command(collection: string, e: MongoDocumentEdit): unknown {
  const q = { _id: e.id };
  if (e.delete) return { delete: collection, deletes: [{ q, limit: 1 }] };
  // A document without operators as `u` replaces the whole document.
  return {
    update: collection,
    updates: [{ q, u: e.replace ?? { $set: e.set } }],
  };
}

function summary(r: MongoEditReport): string {
  const part = (n: number, one: TextKey, many: TextKey) =>
    n > 0 ? tr(n === 1 ? one : many, { n }) : "";
  return (
    [
      part(r.updated, "edit.docUpdatedOne", "edit.docUpdatedMany"),
      part(r.replaced, "edit.docReplacedOne", "edit.docReplacedMany"),
      part(r.deleted, "edit.docDeletedOne", "edit.docDeletedMany"),
    ]
      .filter(Boolean)
      .join(", ") || tr("edit.noneChanged")
  );
}

function targetOf(
  { conn, result }: EditContext,
  db: string,
  collection: string,
): EditTarget {
  const docs = result.documents ?? [];
  return {
    // Columns are the top-level field names, so a column is a field; `_id` never changes.
    gridKey: (col) => {
      const name = result.columns[col];
      return name !== undefined && name !== "_id" && addressable(name)
        ? name
        : null;
    },
    fromText: (row, key, text) => {
      const stored = getPath(docs[row], key);
      try {
        if (stored === undefined) throw new Error(tr("edit.noSuchField"));
        return parseLike(stored, text);
      } catch (e) {
        throw new Error(`${key}: ${e instanceof Error ? e.message : e}`);
      }
    },
    toText: gridText,
    preview: async (p) =>
      editsOf(docs, p)
        .map((e) => pretty(command(collection, e)))
        .join("\n\n"),
    apply: async (p) =>
      summary(
        await api.mongoApplyEdits(conn.id, db, collection, editsOf(docs, p)),
      ),
  };
}

/** MongoDB document editing. */
export const mongoEditing: EngineEditing = {
  prepare: async (ctx): Promise<EditSupport> => {
    const source = querySource(ctx.query);
    if (!source)
      return {
        readOnly: tr("edit.onlyFind"),
      };
    if (source.projected)
      return {
        readOnly: tr("edit.projected"),
      };
    if (!(ctx.result.documents ?? []).every(hasId))
      return { readOnly: tr("edit.noId") };
    const db = ctx.db ?? ctx.conn.database;
    if (!db) return { readOnly: tr("edit.noDb") };
    return { target: targetOf(ctx, db, source.collection) };
  },
};
