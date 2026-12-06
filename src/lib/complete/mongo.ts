// What a caret in a MongoDB command is asking for: the shell form
// (`db.users.find({ … })`) and the JSON command document (`{"find": "users", "filter": { … }}`).
// Pure: the Monaco provider turns the answer into suggestions from the cached schema.

/** What a key of an object can be, for the provider to list. */
export type KeyKind = "field" | "queryOp" | "cmpOp" | "updateOp" | "stage";

/** The text a suggestion replaces; for a string, what is inside the quotes. */
export interface Span {
  from: number;
  to: number;
}

export type MongoContext =
  | { kind: "none" }
  /** Inside a string that names a collection: `"find": "`, `getCollection("`. */
  | ({ kind: "collection" } & Span)
  /** After `db.`: collections and database methods. */
  | ({ kind: "dbMember" } & Span)
  /** After `db.users.` or after a cursor call (`find(…).`). */
  | ({ kind: "method"; collection: string | null; cursor: boolean } & Span)
  /** A key position of an object. `quoted`: the caret is inside the key's quotes. */
  | ({
      kind: "key";
      offer: KeyKind[];
      collection: string | null;
      quoted: boolean;
      /** The text is a JSON command document, where keys must be quoted. */
      json: boolean;
    } & Span)
  /** Inside a `"$field"` string of an aggregation expression. */
  | ({ kind: "fieldRef"; collection: string | null } & Span);

interface Tok {
  type: "ident" | "string" | "num" | "punct";
  /** A string without its quotes. */
  text: string;
  start: number;
  end: number;
  /** A string without a closing quote (strings end at the line end). */
  open?: boolean;
}

function tokenize(text: string) {
  const toks: Tok[] = [];
  const comments: { start: number; end: number; open: boolean }[] = [];
  let i = 0;
  while (i < text.length) {
    const c = text[i];
    if (/\s/.test(c)) {
      i++;
    } else if (c === "/" && text[i + 1] === "/") {
      const nl = text.indexOf("\n", i);
      const end = nl < 0 ? text.length : nl;
      comments.push({ start: i, end, open: true });
      i = end;
    } else if (c === "/" && text[i + 1] === "*") {
      const close = text.indexOf("*/", i + 2);
      const end = close < 0 ? text.length : close + 2;
      comments.push({ start: i, end, open: close < 0 });
      i = end;
    } else if (c === '"' || c === "'") {
      let j = i + 1;
      while (j < text.length && text[j] !== c && text[j] !== "\n") {
        j += text[j] === "\\" ? 2 : 1;
      }
      const closed = text[j] === c;
      const end = Math.min(closed ? j + 1 : j, text.length);
      toks.push({
        type: "string",
        text: text.slice(i + 1, Math.min(j, text.length)),
        start: i,
        end,
        open: !closed,
      });
      i = end;
    } else if (/[\p{L}_$]/u.test(c)) {
      let j = i + 1;
      while (j < text.length && /[\p{L}\p{N}_$]/u.test(text[j])) j++;
      toks.push({ type: "ident", text: text.slice(i, j), start: i, end: j });
      i = j;
    } else if (/\d/.test(c)) {
      let j = i + 1;
      while (j < text.length && /[\w.]/.test(text[j])) j++;
      toks.push({ type: "num", text: text.slice(i, j), start: i, end: j });
      i = j;
    } else {
      toks.push({ type: "punct", text: c, start: i, end: i + 1 });
      i++;
    }
  }
  return { toks, comments };
}

const isP = (t: Tok | undefined, ...texts: string[]) =>
  t?.type === "punct" && texts.includes(t.text);

/** Index of the bracket that closes (or opens) each bracket token. */
function pairs(toks: Tok[]) {
  const pair = new Map<number, number>();
  const stack: number[] = [];
  toks.forEach((t, k) => {
    if (isP(t, "{", "[", "(")) stack.push(k);
    else if (isP(t, "}", "]", ")")) {
      const open = stack.pop();
      if (open !== undefined) {
        pair.set(open, k);
        pair.set(k, open);
      }
    }
  });
  return pair;
}

/** What an object or array is, from where it sits. */
type Role =
  | "command"
  | "query"
  | "fields"
  | "operators"
  | "stages"
  | "stage"
  | "update"
  | "queries"
  | "specs"
  | "spec"
  | "docs"
  | "other";

interface Frame {
  open: "{" | "[" | "(";
  role: Role;
  /** Inside an aggregation pipeline, where `"$field"` strings name fields. */
  pipeline: boolean;
  /** `{`: the key whose value is being written. */
  key: string | null;
  /** `{`: after the key's colon. */
  inValue: boolean;
  /** `{`: keys finished so far. `[` and `(`: the element or argument being written. */
  index: number;
  /** `(`: the token index of the method called. */
  callee?: number;
}

/** Roles of the arguments of shell methods; an array role means the argument is an array. */
const ARGS: Record<string, (Role | undefined)[]> = {
  find: ["query", "fields"],
  findOne: ["query", "fields"],
  countDocuments: ["query"],
  count: ["query"],
  distinct: [undefined, "query"],
  deleteOne: ["query"],
  deleteMany: ["query"],
  remove: ["query"],
  updateOne: ["query", "update"],
  updateMany: ["query", "update"],
  update: ["query", "update"],
  replaceOne: ["query", "fields"],
  findOneAndUpdate: ["query", "update"],
  findOneAndDelete: ["query"],
  findOneAndReplace: ["query", "fields"],
  sort: ["fields"],
  projection: ["fields"],
  hint: ["fields"],
  insertOne: ["fields"],
  createIndex: ["fields"],
  aggregate: ["stages"],
  insertMany: ["docs"],
};
const ARRAY_ROLES: Role[] = ["stages", "docs"];

/** Stages whose object keys are field names. */
const FIELD_STAGES = ["$project", "$sort"];

/** The role of an object or array an element of an array has. */
const ELEMENT: Partial<Record<Role, Role>> = {
  stages: "stage",
  queries: "query",
  specs: "spec",
  docs: "fields",
};

/**
 * The role of a `{` or `[` opened inside `parent` (`method`: the shell method `parent` is the
 * argument list of, if it is one).
 */
function childRole(
  parent: Frame | undefined,
  open: string,
  method: string,
): Role {
  const obj = open === "{";
  if (!parent) return obj ? "command" : "other";
  if (parent.open === "(") {
    const role = ARGS[method]?.[parent.index];
    return role && ARRAY_ROLES.includes(role) === !obj ? role : "other";
  }
  if (parent.open === "[")
    return obj ? (ELEMENT[parent.role] ?? "other") : "other";
  const key = parent.key ?? "";
  switch (parent.role) {
    case "command":
      if (obj && ["filter", "query", "q"].includes(key)) return "query";
      if (obj && ["projection", "sort", "hint"].includes(key)) return "fields";
      if (!obj && key === "pipeline") return "stages";
      if (!obj && ["updates", "deletes"].includes(key)) return "specs";
      if (!obj && key === "documents") return "docs";
      return "other";
    case "query":
      if (["$and", "$or", "$nor"].includes(key))
        return obj ? "other" : "queries";
      // A field's value: `{ age: { … } }`.
      return obj && !key.startsWith("$") ? "operators" : "other";
    case "operators":
      if (key === "$elemMatch") return obj ? "query" : "other";
      return obj && key === "$not" ? "operators" : "other";
    case "stage":
      if (!obj) return "other";
      if (key === "$match") return "query";
      return FIELD_STAGES.includes(key) ? "fields" : "other";
    case "update":
      return obj ? "fields" : "other";
    case "spec":
      if (key === "q") return obj ? "query" : "other";
      return obj && key === "u" ? "update" : "other";
    default:
      return "other";
  }
}

const KEYS: Partial<Record<Role, KeyKind[]>> = {
  query: ["field", "queryOp"],
  fields: ["field"],
  operators: ["cmpOp"],
  stage: ["stage"],
  update: ["updateOp"],
};

/** Calls that return a cursor, so another cursor method can follow. */
const CURSOR_CALLS = [
  "find",
  "aggregate",
  "sort",
  "limit",
  "skip",
  "projection",
  "hint",
  "collation",
  "batchSize",
  "maxTimeMS",
  "allowDiskUse",
];
const CLOSES: Record<string, string> = { "}": "{", "]": "[", ")": "(" };

/**
 * The collection a method call is on: walks `db.users.find(…).sort(` back to `users`
 * (also `db.getCollection("users")` and `db["users"]`).
 */
function chainCollection(
  toks: Tok[],
  pair: Map<number, number>,
  method: number,
): string | null {
  let i = method;
  for (;;) {
    if (!isP(toks[i - 1], ".")) return null;
    const p = i - 2;
    const t = toks[p];
    const dbBefore = (k: number) =>
      isP(toks[k - 1], ".") && toks[k - 2]?.text === "db";
    if (t?.type === "ident") return dbBefore(p) ? t.text : null;
    if (isP(t, "]")) {
      const open = pair.get(p);
      const name = open === undefined ? undefined : toks[open + 1];
      return name?.type === "string" && toks[(open ?? 0) - 1]?.text === "db"
        ? name.text
        : null;
    }
    if (!isP(t, ")")) return null;
    const open = pair.get(p);
    const callee = open === undefined ? undefined : toks[open - 1];
    if (open === undefined || callee?.type !== "ident") return null;
    if (callee.text === "getCollection") {
      const name = toks[open + 1];
      return name?.type === "string" && dbBefore(open - 1) ? name.text : null;
    }
    i = open - 1;
  }
}

const NONE: MongoContext = { kind: "none" };

/** What the caret at `offset` of the editor text `text` is completing. */
export function mongoContext(text: string, offset: number): MongoContext {
  const { toks, comments } = tokenize(text);
  if (
    comments.some(
      (c) =>
        offset > c.start && (offset < c.end || (c.open && offset <= c.end)),
    )
  ) {
    return NONE;
  }
  const cur = toks.findIndex(
    (t) =>
      t.start < offset &&
      ((t.type === "string" && (offset < t.end || t.open)) ||
        (t.type === "ident" && offset <= t.end)),
  );
  const before = cur >= 0 ? cur : toks.filter((t) => t.end <= offset).length;
  const pair = pairs(toks);

  // The brackets open around the caret.
  const stack: Frame[] = [];
  for (let k = 0; k < before; k++) {
    const t = toks[k];
    const top = stack[stack.length - 1];
    if (isP(t, "{", "[", "(")) {
      const call = isP(t, "(") && toks[k - 1]?.type === "ident";
      const method =
        top?.callee === undefined ? "" : (toks[top.callee]?.text ?? "");
      const role = call ? "other" : childRole(top, t.text, method);
      stack.push({
        open: t.text as Frame["open"],
        role,
        pipeline: !!top?.pipeline || role === "stages",
        key: null,
        inValue: false,
        index: 0,
        callee: call ? k - 1 : undefined,
      });
    } else if (isP(t, "}", "]", ")")) {
      if (top && top.open === CLOSES[t.text]) stack.pop();
    } else if (top?.open === "{" && isP(t, ":") && !top.inValue) {
      const key = toks[k - 1];
      top.key = key?.type === "punct" ? null : (key?.text ?? null);
      top.inValue = true;
    } else if (isP(t, ",")) {
      if (top?.open === "{") {
        top.inValue = false;
        top.key = null;
        top.index++;
      } else if (top) top.index++;
    }
  }
  const top = stack[stack.length - 1];

  const json = text.trimStart().startsWith("{");
  /** The collection of the command being written. */
  const collection = (): string | null => {
    const root = stack[0];
    if (root?.role === "command" && toks[0]?.text === "{") {
      const name = toks[3];
      return isP(toks[2], ":") && name?.type === "string" ? name.text : null;
    }
    for (let k = stack.length - 1; k >= 0; k--) {
      const callee = stack[k].callee;
      if (stack[k].open === "(" && callee !== undefined) {
        return chainCollection(toks, pair, callee);
      }
    }
    return null;
  };
  const keyOk = (from: number) => {
    // A key follows `{` or `,`.
    const next = toks.findIndex((t) => t.end > from);
    return isP(toks[(next < 0 ? toks.length : next) - 1], "{", ",");
  };

  const word = cur >= 0 ? toks[cur] : undefined;
  if (word?.type === "string") {
    const span = {
      from: word.start + 1,
      to: word.open ? word.end : word.end - 1,
    };
    const typed = text.slice(span.from, offset);
    if (!top) return NONE;
    if (top.open === "(") {
      const name = top.callee === undefined ? "" : toks[top.callee].text;
      return top.index === 0 && name === "getCollection"
        ? { kind: "collection", ...span }
        : NONE;
    }
    if (top.open === "{" && !top.inValue) {
      const offer = KEYS[top.role];
      return offer && keyOk(word.start)
        ? {
            kind: "key",
            offer,
            collection: collection(),
            quoted: true,
            json,
            ...span,
          }
        : NONE;
    }
    if (top.open === "{" && top.role === "command" && top.index === 0) {
      return { kind: "collection", ...span };
    }
    return top.pipeline && typed.startsWith("$")
      ? { kind: "fieldRef", collection: collection(), ...span }
      : NONE;
  }

  const span = word
    ? { from: word.start, to: word.end }
    : { from: offset, to: offset };

  // A key of an object: `{ na`, `{ a: 1, `, also a dotted path like `address.ci`.
  if (top?.open === "{" && !top.inValue) {
    let first = before;
    const startOf = (k: number) =>
      k === before && cur < 0 ? offset : toks[k]?.start;
    while (
      isP(toks[first - 1], ".") &&
      toks[first - 2]?.type === "ident" &&
      toks[first - 1].end === startOf(first) &&
      toks[first - 2].end === toks[first - 1].start
    ) {
      first -= 2;
    }
    const offer = KEYS[top.role];
    const from = first < before ? toks[first].start : span.from;
    return offer && keyOk(from)
      ? {
          kind: "key",
          offer,
          collection: collection(),
          quoted: false,
          json,
          from,
          to: span.to,
        }
      : NONE;
  }

  // `db.`, `db.users.`, `db.users.find(…).`
  if (!isP(toks[before - 1], ".")) return NONE;
  const base = before - 2;
  const t = toks[base];
  if (t?.type === "ident" && t.text === "db" && !isP(toks[base - 1], ".")) {
    return { kind: "dbMember", ...span };
  }
  if (isP(t, ")")) {
    const open = pair.get(base);
    const callee = open === undefined ? undefined : toks[open - 1];
    if (open === undefined || callee?.type !== "ident") return NONE;
    if (callee.text === "getCollection") {
      const name = toks[open + 1];
      return {
        kind: "method",
        collection: name?.type === "string" ? name.text : null,
        cursor: false,
        ...span,
      };
    }
    return CURSOR_CALLS.includes(callee.text)
      ? {
          kind: "method",
          collection: chainCollection(toks, pair, open - 1),
          cursor: true,
          ...span,
        }
      : NONE;
  }
  // `db.users.`: the name before the dot is a collection, and `db.` ahead of it
  const collectionName =
    t?.type === "ident" &&
    isP(toks[base - 1], ".") &&
    toks[base - 2]?.text === "db"
      ? t.text
      : isP(t, "]") && toks[(pair.get(base) ?? 0) - 1]?.text === "db"
        ? toks[(pair.get(base) ?? 0) + 1]?.text
        : undefined;
  return collectionName !== undefined
    ? { kind: "method", collection: collectionName, cursor: false, ...span }
    : NONE;
}
