// Pure builders for the MongoDB queries the menus generate. They write the mongo shell's syntax
// (db.users.find({…}), src-tauri/src/db/mongo_shell.rs reads it); JSON command documents still
// run, but are no longer what the app generates. Documents come from QueryResult.documents:
// canonical Extended JSON, which is written as the shell's constructors (ObjectId("…"),
// NumberLong("…"), ISODate("…")) so the parser reads it back type for type.

/** Rows a generated find returns, like the tree's starter query. */
export const FIND_LIMIT = 100;

type Doc = Record<string, unknown>;

const isObject = (v: unknown): v is Doc =>
  v !== null && typeof v === "object" && !Array.isArray(v);

/** One line with a space after ":" and ",", like the starter query. */
export function oneLine(v: unknown): string {
  if (Array.isArray(v)) return `[${v.map(oneLine).join(", ")}]`;
  if (isObject(v)) {
    const fields = Object.entries(v).map(
      ([k, x]) => `${JSON.stringify(k)}: ${oneLine(x)}`,
    );
    return `{${fields.join(", ")}}`;
  }
  return JSON.stringify(v);
}

/** Indented JSON for an editor; short values stay on one line so Extended JSON wrappers stay readable. */
export function pretty(v: unknown, indent = ""): string {
  const flat = oneLine(v);
  if (flat.length <= 72 - indent.length) return flat;
  const inner = `${indent}  `;
  if (Array.isArray(v)) {
    const items = v.map((x) => `${inner}${pretty(x, inner)}`);
    return `[\n${items.join(",\n")}\n${indent}]`;
  }
  if (isObject(v)) {
    const fields = Object.entries(v).map(
      ([k, x]) => `${inner}${JSON.stringify(k)}: ${pretty(x, inner)}`,
    );
    return `{\n${fields.join(",\n")}\n${indent}}`;
  }
  return flat;
}

// ---- The mongo shell's syntax ----

const BARE_KEY = /^[A-Za-z_$][\w$]*$/;
const BARE_NAME = /^[A-Za-z_][A-Za-z0-9_]*$/;
const NUMBER_TEXT = /^-?\d+(\.\d+)?([eE][+-]?\d+)?$/;

/** The pattern of a regular expression literal: a `/` outside a class is escaped, a line break is written out. */
function regexBody(pattern: string): string {
  let out = "";
  let inClass = false;
  for (let i = 0; i < pattern.length; i++) {
    const c = pattern[i];
    if (c === "\\") {
      out += c + (pattern[i + 1] ?? "");
      i++;
    } else if (c === "\n") out += "\\n";
    else if (c === "\r") out += "\\r";
    else {
      if (c === "[") inClass = true;
      else if (c === "]") inClass = false;
      out += c === "/" && !inClass ? "\\/" : c;
    }
  }
  return out || "(?:)";
}

/** A 16-byte base64 binary as the UUID it holds; null for any other. */
function uuidText(base64: string): string | null {
  try {
    const bytes = atob(base64);
    if (bytes.length !== 16) return null;
    const hex = Array.from(bytes, (c) =>
      c.charCodeAt(0).toString(16).padStart(2, "0"),
    ).join("");
    return [8, 4, 4, 4, 12]
      .map((n, i, all) => {
        const from = all.slice(0, i).reduce((a, b) => a + b, 0);
        return hex.slice(from, from + n);
      })
      .join("-");
  } catch {
    return null;
  }
}

/** A canonical Extended JSON wrapper (or plain scalar) as the shell writes it; null for objects and arrays, and for wrappers of an unexpected shape. */
function shellScalar(v: unknown): string | null {
  if (v === null || typeof v !== "object") return JSON.stringify(v) ?? null;
  if (Array.isArray(v)) return null;
  const entries = Object.entries(v);
  if (entries.length !== 1) return null;
  const [key, x] = entries[0];
  const str = typeof x === "string" ? JSON.stringify(x) : null;
  switch (key) {
    case "$oid":
      return str && `ObjectId(${str})`;
    // A plain integer is an Int32 for the parser.
    case "$numberInt":
      return typeof x === "string" && /^-?\d+$/.test(x) ? x : null;
    case "$numberLong":
      return str && `NumberLong(${str})`;
    case "$numberDecimal":
      return str && `NumberDecimal(${str})`;
    case "$numberDouble":
      if (typeof x !== "string") return null;
      if (x === "NaN" || x === "Infinity" || x === "-Infinity") return x;
      if (!NUMBER_TEXT.test(x)) return null;
      return /[.eE]/.test(x) ? x : `${x}.0`;
    case "$date": {
      if (str) return `ISODate(${str})`;
      if (!isObject(x) || typeof x.$numberLong !== "string") return null;
      const d = new Date(Number(x.$numberLong));
      // toISOString only covers years 0 to 9999; the constructor takes milliseconds beyond.
      return d.getTime() >= -62167219200000 && d.getUTCFullYear() <= 9999
        ? `ISODate(${JSON.stringify(d.toISOString())})`
        : `new Date(${x.$numberLong})`;
    }
    case "$binary": {
      if (!isObject(x)) return null;
      const { base64, subType } = x;
      if (typeof base64 !== "string" || typeof subType !== "string")
        return null;
      const sub = Number.parseInt(subType, 16);
      const uuid = sub === 4 ? uuidText(base64) : null;
      return uuid
        ? `UUID(${JSON.stringify(uuid)})`
        : `BinData(${sub}, ${JSON.stringify(base64)})`;
    }
    case "$timestamp":
      return isObject(x) && typeof x.t === "number" && typeof x.i === "number"
        ? `Timestamp(${x.t}, ${x.i})`
        : null;
    case "$regularExpression":
      return isObject(x) &&
        typeof x.pattern === "string" &&
        typeof x.options === "string"
        ? `/${regexBody(x.pattern)}/${x.options}`
        : null;
    case "$minKey":
      return "MinKey()";
    case "$maxKey":
      return "MaxKey()";
  }
  return null;
}

/** A canonical Extended JSON value on one line, the way the mongo shell prints it: `{ _id: ObjectId("…"), n: NumberLong("5") }`. */
export function shellLine(v: unknown): string {
  const scalar = shellScalar(v);
  if (scalar !== null) return scalar;
  if (Array.isArray(v)) return `[${v.map(shellLine).join(", ")}]`;
  if (!isObject(v)) return "null";
  const fields = Object.entries(v).map(
    ([k, x]) => `${BARE_KEY.test(k) ? k : JSON.stringify(k)}: ${shellLine(x)}`,
  );
  return fields.length ? `{ ${fields.join(", ")} }` : "{}";
}

/** Like `shellLine`, broken over lines (indented from `indent`) when it does not fit. */
export function shellPretty(v: unknown, indent = ""): string {
  const flat = shellLine(v);
  if (flat.length <= 72 - indent.length || shellScalar(v) !== null) return flat;
  const inner = `${indent}  `;
  if (Array.isArray(v)) {
    const items = v.map((x) => `${inner}${shellPretty(x, inner)}`);
    return `[\n${items.join(",\n")}\n${indent}]`;
  }
  if (isObject(v)) {
    const fields = Object.entries(v).map(
      ([k, x]) =>
        `${inner}${BARE_KEY.test(k) ? k : JSON.stringify(k)}: ${shellPretty(x, inner)}`,
    );
    return `{\n${fields.join(",\n")}\n${indent}}`;
  }
  return flat;
}

/** `db.users`, or `db.getCollection("my-users")` when the name is not a plain identifier. */
export const collectionRef = (name: string) =>
  BARE_NAME.test(name)
    ? `db.${name}`
    : `db.getCollection(${JSON.stringify(name)})`;

/** Canonical → relaxed Extended JSON (what Compass shows and copies), keeping the canonical form where a JS number or ISO date cannot hold the value. */
export function relaxed(v: unknown): unknown {
  if (v === null || typeof v !== "object") return v;
  if (Array.isArray(v)) return v.map(relaxed);
  const entries = Object.entries(v);
  const [k, x] = entries.length === 1 ? entries[0] : [];
  if (k === "$numberInt" || k === "$numberLong" || k === "$numberDouble") {
    const n = Number(x);
    const exact =
      Number.isSafeInteger(n) || (k === "$numberDouble" && Number.isFinite(n));
    return exact ? n : v;
  }
  if (k === "$date" && x && typeof x === "object" && "$numberLong" in x) {
    const d = new Date(Number(x.$numberLong));
    // The relaxed form only covers years 1970 to 9999.
    return d.getTime() >= 0 && d.getUTCFullYear() <= 9999
      ? { $date: d.toISOString() }
      : v;
  }
  if (k?.startsWith("$")) return v;
  return Object.fromEntries(entries.map(([k, x]) => [k, relaxed(x)]));
}

// ---- Where a result came from ----

export interface QuerySource {
  command: "find" | "aggregate";
  collection: string;
  /** find: its filter. */
  filter: unknown;
  /** aggregate: its stages. */
  pipeline: unknown[];
  /** A find with a projection: the documents show only some of their fields. */
  projected: boolean;
}

/** Stages that return whole documents of the collection, so `_id` still names a stored one. */
const KEEPS_DOCUMENTS: Record<string, true> = {
  $match: true,
  $sort: true,
  $limit: true,
  $skip: true,
  $sample: true,
};

/** The collection a find (or a document-preserving aggregate) read; null for anything else. */
export function querySource(query: string): QuerySource | null {
  let command: unknown;
  try {
    command = JSON.parse(query);
  } catch {
    return null;
  }
  if (!isObject(command)) return null;
  const [name, collection] = Object.entries(command)[0] ?? [];
  if (typeof collection !== "string" || collection === "") return null;
  if (name === "find") {
    return {
      command: "find",
      collection,
      filter: command.filter ?? {},
      pipeline: [],
      projected:
        isObject(command.projection) &&
        Object.keys(command.projection).length > 0,
    };
  }
  const { pipeline } = command;
  if (
    name === "aggregate" &&
    Array.isArray(pipeline) &&
    pipeline.every(
      (stage) =>
        isObject(stage) &&
        Object.keys(stage).every((key) => KEEPS_DOCUMENTS[key] === true),
    )
  ) {
    return {
      command: "aggregate",
      collection,
      filter: {},
      pipeline,
      projected: false,
    };
  }
  return null;
}

// ---- Queries the app runs (read-only) ----

export function findRun(
  collection: string,
  filter: unknown,
  sort?: Doc,
): string {
  const ordered = sort ? `.sort(${shellLine(sort)})` : "";
  return `${collectionRef(collection)}.find(${shellLine(filter)})${ordered}.limit(${FIND_LIMIT})`;
}

/** The same query sorted by `path`. */
export function sortRun(
  source: QuerySource,
  path: string,
  dir: 1 | -1,
): string {
  if (source.command === "find") {
    return findRun(source.collection, source.filter, { [path]: dir });
  }
  const pipeline = [...source.pipeline, { $sort: { [path]: dir } }];
  return `${collectionRef(source.collection)}.aggregate(${shellLine(pipeline)})`;
}

// ---- Statements for an editor (never run by the app) ----

const withoutId = (doc: unknown): Doc =>
  Object.fromEntries(
    Object.entries(isObject(doc) ? doc : {}).filter(([k]) => k !== "_id"),
  );

export const hasId = (doc: unknown) => isObject(doc) && "_id" in doc;

export const idOf = (doc: unknown) => (isObject(doc) ? doc._id : undefined);

export const findByIdQuery = (collection: string, doc: unknown) =>
  `${collectionRef(collection)}.find(${shellPretty({ _id: idOf(doc) })})`;

/** A new document with the same fields; the server assigns its `_id`. */
export const insertCopyQuery = (collection: string, doc: unknown) =>
  `${collectionRef(collection)}.insertOne(${shellPretty(withoutId(doc))})`;

export type TemplateKind =
  | "find"
  | "aggregate"
  | "insertOne"
  | "updateMany"
  | "deleteMany";

/**
 * Skeletons to fill in. The write templates match `field: "value"`, so running one unedited
 * changes nothing.
 */
export function templateQuery(kind: TemplateKind, collection: string): string {
  const c = collectionRef(collection);
  switch (kind) {
    case "find":
      return `${c}.find({}, {}).sort({ _id: -1 }).limit(${FIND_LIMIT})`;
    case "aggregate":
      return `${c}.aggregate(${shellPretty([
        { $match: {} },
        { $group: { _id: "$field", count: { $sum: 1 } } },
        { $sort: { count: -1 } },
      ])})`;
    case "insertOne":
      return `${c}.insertOne({ field: "value" })`;
    case "updateMany":
      return `${c}.updateMany({ field: "value" }, { $set: { field: "new value" } })`;
    case "deleteMany":
      return `${c}.deleteMany({ field: "value" })`;
  }
}

// ---- Values ----

/** The `$type` alias of a canonical Extended JSON value. */
export function bsonTypeOf(v: unknown): string {
  if (v === null) return "null";
  if (typeof v === "string") return "string";
  if (typeof v === "boolean") return "bool";
  if (typeof v === "number") return "number";
  if (Array.isArray(v)) return "array";
  const keys = Object.keys(v as object);
  if (keys.length === 1) {
    switch (keys[0]) {
      case "$oid":
        return "objectId";
      case "$numberInt":
        return "int";
      case "$numberLong":
        return "long";
      case "$numberDouble":
        return "double";
      case "$numberDecimal":
        return "decimal";
      case "$date":
        return "date";
      case "$binary":
        return "binData";
      case "$regularExpression":
        return "regex";
      case "$timestamp":
        return "timestamp";
      case "$minKey":
        return "minKey";
      case "$maxKey":
        return "maxKey";
      case "$code":
        return "javascript";
      case "$symbol":
        return "symbol";
      case "$undefined":
        return "undefined";
    }
  }
  return "object";
}

export const isObjectId = (v: unknown): boolean =>
  isObject(v) && Object.keys(v).length === 1 && typeof v.$oid === "string";

/** An `_id` as plain text: an ObjectId's hex, a string as is, anything else as JSON. */
export function idText(id: unknown): string {
  if (isObjectId(id)) return String((id as Doc).$oid);
  if (typeof id === "string") return id;
  return JSON.stringify(relaxed(id));
}

const squash = (s: string) => s.toLowerCase().replace(/[_-]/g, "");

/** The collection an ObjectId field most likely points to: `userId` → `users`. */
export function guessCollection(
  field: string,
  collections: string[],
): string | undefined {
  const base = /^(.+?)(?:_ids?|Ids?|IDs?)$/.exec(field)?.[1] ?? field;
  const candidates = [
    base,
    `${base}s`,
    `${base}es`,
    base.replace(/y$/, "ies"),
  ].map(squash);
  for (const candidate of candidates) {
    const hit = collections.find((c) => squash(c) === candidate);
    if (hit) return hit;
  }
  return undefined;
}
