import {
  dollarTag,
  pgCommentEnd,
  splitPostgres,
  splitSql,
  splitSqlite,
} from "../run/split.ts";
import type { Range } from "../run/types.ts";

// What a caret in MySQL, SQLite or PostgreSQL text is asking for. Pure: the Monaco provider turns
// the answer into suggestions from the cached schema.

export type SqlDialect = "mysql" | "mariadb" | "sqlite" | "postgres";

/** A table a statement reads or writes, as named in it. */
export interface TableRef {
  db?: string;
  table: string;
  alias?: string;
}

/** The text a suggestion replaces: the word (or backtick name) under the caret. */
export interface At {
  from: number;
  to: number;
  /** The replaced text starts with a backtick, so a name goes in quoted. */
  tick: boolean;
}

export type SqlContext =
  | { kind: "none" }
  /** Only keywords make sense (after a table name, say). */
  | ({ kind: "keyword" } & At)
  | ({ kind: "database" } & At)
  /** A table or view name; `db` when written `db.`. */
  | ({ kind: "table"; db?: string } & At)
  /** The column list of `INSERT INTO table (`. */
  | ({ kind: "insertColumns"; table: TableRef } & At)
  /** A value or column: columns of `tables`, keywords and functions. */
  | ({ kind: "expr"; tables: TableRef[] } & At)
  /** After `x.` or `x.y.`: an alias, table or database; the provider resolves which. */
  | ({ kind: "qualified"; parts: string[]; tables: TableRef[] } & At);

interface Tok {
  type: "word" | "tick" | "string" | "punct";
  /** A backtick name without its quotes. */
  text: string;
  start: number;
  end: number;
  /** A string or backtick name that is not closed. */
  open?: boolean;
}

interface Comment {
  start: number;
  end: number;
  /** Not closed: a line comment, which the end of the line closes, or a block cut off by the end of the text. */
  open: boolean;
}

const WORD = /[\p{L}\p{N}_$@]/u;

/**
 * SQLite and PostgreSQL: `"…"` is a name too, `--` needs no space after it, `#` is no comment,
 * strings take no backslash escapes (PostgreSQL's `E'…'` does). SQLite also quotes names in `[…]`;
 * PostgreSQL has dollar-quoted strings and nested block comments.
 */
function tokenize(sql: string, dialect: SqlDialect) {
  const mysql = dialect === "mysql" || dialect === "mariadb";
  const toks: Tok[] = [];
  const comments: Comment[] = [];
  let i = 0;
  const lineEnd = (from: number) => {
    const n = sql.indexOf("\n", from);
    return n < 0 ? sql.length : n;
  };
  while (i < sql.length) {
    const c = sql[i];
    const tag = dialect === "postgres" && c === "$" ? dollarTag(sql, i) : null;
    if (/\s/.test(c)) {
      i++;
    } else if (
      (c === "-" &&
        sql[i + 1] === "-" &&
        (!mysql || /\s|^$/.test(sql[i + 2] ?? ""))) ||
      (c === "#" && mysql)
    ) {
      const end = lineEnd(i);
      comments.push({ start: i, end, open: true });
      i = end;
    } else if (c === "/" && sql[i + 1] === "*") {
      const at = sql.indexOf("*/", i + 2);
      const close =
        dialect === "postgres" ? pgCommentEnd(sql, i) : at < 0 ? -1 : at + 2;
      const end = close < 0 ? sql.length : close;
      comments.push({ start: i, end, open: close < 0 });
      i = end;
    } else if (tag) {
      const close = sql.indexOf(tag, i + tag.length);
      const end = close < 0 ? sql.length : close + tag.length;
      toks.push({
        type: "string",
        text: sql.slice(i + tag.length, close < 0 ? end : close),
        start: i,
        end,
        open: close < 0,
      });
      i = end;
    } else if (
      c === "'" ||
      c === '"' ||
      c === "`" ||
      (dialect === "sqlite" && c === "[")
    ) {
      // A doubled quote stays inside; MySQL strings and PostgreSQL's E'…' also take backslash escapes.
      const prev = toks[toks.length - 1];
      const escapes = mysql
        ? c !== "`"
        : dialect === "postgres" &&
          c === "'" &&
          prev?.end === i &&
          /^[eE]$/.test(prev.text);
      const close = c === "[" ? "]" : c;
      let j = i + 1;
      let text = "";
      let closed = false;
      while (j < sql.length) {
        if (escapes && sql[j] === "\\") {
          text += sql.slice(j, j + 2);
          j += 2;
        } else if (sql[j] === close) {
          if (c !== "[" && sql[j + 1] === close) {
            text += close;
            j += 2;
          } else {
            closed = true;
            j++;
            break;
          }
        } else {
          text += sql[j++];
        }
      }
      toks.push({
        type: c === "`" || (!mysql && c !== "'") ? "tick" : "string",
        text,
        start: i,
        end: Math.min(j, sql.length),
        open: !closed,
      });
      i = Math.min(j, sql.length);
    } else if (WORD.test(c)) {
      let j = i + 1;
      while (j < sql.length && WORD.test(sql[j])) j++;
      toks.push({ type: "word", text: sql.slice(i, j), start: i, end: j });
      i = j;
    } else {
      toks.push({ type: "punct", text: c, start: i, end: i + 1 });
      i++;
    }
  }
  return { toks, comments };
}

const upper = (t: Tok | undefined) =>
  t?.type === "word" ? t.text.toUpperCase() : "";

/** Words that follow a table name without being its alias or its name. */
const NOT_A_NAME = new Set(
  `WHERE ON USING LEFT RIGHT INNER OUTER CROSS NATURAL JOIN STRAIGHT_JOIN GROUP ORDER HAVING LIMIT SET UNION
  FOR LOCK WINDOW PARTITION USE IGNORE FORCE FULL VALUES VALUE SELECT INTO FROM WITH EXCEPT INTERSECT OFFSET RETURNING`.split(
    /\s+/,
  ),
);
/** Between `UPDATE`/`INSERT INTO` and the table. */
const MODIFIERS = new Set(
  "LOW_PRIORITY IGNORE QUICK DELAYED HIGH_PRIORITY".split(" "),
);

/** A table, column, schema or alias name: a backtick name, or a word that is not a keyword or a number. */
const isName = (t: Tok | undefined): t is Tok =>
  !!t &&
  (t.type === "tick" ||
    (t.type === "word" && !/^\d+$/.test(t.text) && !NOT_A_NAME.has(upper(t))));

/** Like `isName`, for a part before a dot: any word that is not a number. */
const isPart = (t: Tok | undefined): t is Tok =>
  !!t && (t.type === "tick" || (t.type === "word" && !/^\d+$/.test(t.text)));

/**
 * The tables the statement's `FROM`, `JOIN`, `UPDATE` and `INSERT INTO` name, with their aliases
 * (`users u`, `users AS u`, `shop.users`). Derived tables and CTE names are not tables of the schema, so
 * they are skipped; `FROM (SELECT …) x` yields nothing.
 */
function tableRefs(toks: Tok[]): TableRef[] {
  const refs: TableRef[] = [];
  const skipGroup = (from: number) => {
    let depth = 0;
    for (let k = from; k < toks.length; k++) {
      if (toks[k].text === "(" && toks[k].type === "punct") depth++;
      if (toks[k].text === ")" && toks[k].type === "punct" && --depth === 0)
        return k + 1;
    }
    return toks.length;
  };
  for (let i = 0; i < toks.length; i++) {
    const kw = upper(toks[i]);
    if (!["FROM", "JOIN", "STRAIGHT_JOIN", "UPDATE", "INTO"].includes(kw))
      continue;
    // An assignment list or a row lock, not a table.
    if (kw === "UPDATE" && ["KEY", "FOR"].includes(upper(toks[i - 1])))
      continue;
    const listed = kw === "FROM" || kw === "UPDATE";
    let j = i + 1;
    while (MODIFIERS.has(upper(toks[j]))) j++;
    for (;;) {
      if (toks[j]?.text === "(" && toks[j].type === "punct") {
        j = skipGroup(j);
        if (upper(toks[j]) === "AS") j++;
        if (isName(toks[j])) j++;
      } else if (isName(toks[j])) {
        const first = toks[j++].text;
        const ref: TableRef = { table: first };
        if (toks[j]?.text === "." && isName(toks[j + 1])) {
          ref.db = first;
          ref.table = toks[j + 1].text;
          j += 2;
        }
        if (upper(toks[j]) === "AS") j++;
        if (isName(toks[j])) ref.alias = toks[j++].text;
        refs.push(ref);
      } else {
        break;
      }
      if (listed && toks[j]?.text === "," && toks[j].type === "punct") j++;
      else break;
    }
  }
  return refs;
}

/** Clause words that decide what comes next. */
const TABLE_CLAUSES = new Set(
  "FROM JOIN STRAIGHT_JOIN UPDATE TABLE INTO DESCRIBE DESC TRUNCATE".split(" "),
);
const EXPR_CLAUSES = new Set(
  "SELECT WHERE ON USING GROUP ORDER HAVING SET VALUES VALUE WINDOW RETURNING".split(
    " ",
  ),
);
const CLAUSES = new Set([
  ...TABLE_CLAUSES,
  ...EXPR_CLAUSES,
  "USE",
  "LIMIT",
  "OFFSET",
]);

/**
 * The clause word the position `end` is in, found walking back over closed parentheses, and the
 * parenthesis around the position (`open`, -1 when there is none).
 */
function clauseBefore(toks: Tok[], end: number) {
  let depth = 0;
  let open = -1;
  for (let k = end - 1; k >= 0; k--) {
    const t = toks[k];
    if (t.type === "punct") {
      if (t.text === ")") depth++;
      else if (t.text === "(") {
        if (depth > 0) depth--;
        else if (open < 0) open = k;
      }
    } else if (depth === 0) {
      const kw = upper(t);
      // `DESC` after a column is a sort order; only a first word describes a table.
      if (CLAUSES.has(kw) && (kw !== "DESC" || k === 0)) {
        return { kw, idx: k, open };
      }
    }
  }
  return { kw: "", idx: -1, open };
}

const NONE: SqlContext = { kind: "none" };

const SPLIT = {
  mysql: splitSql,
  mariadb: splitSql,
  sqlite: splitSqlite,
  postgres: splitPostgres,
};

/** What the caret at `offset` of the editor text `text`, read in `dialect`, is completing. */
export function sqlContext(
  text: string,
  offset: number,
  dialect: SqlDialect = "mysql",
): SqlContext {
  // The statement the caret is in: the last one that starts before it, unless a delimiter has
  // ended it since (after a `;` a new statement starts).
  let last: Range | undefined;
  for (const r of SPLIT[dialect](text)) {
    if (r.start > offset) break;
    last = r;
  }
  // Only that statement and the line the caret is on are read: on a long script, tokenizing
  // all of it on every keystroke costs far more than the suggestions are worth.
  const from = last?.start ?? 0;
  const nl = text.indexOf("\n", offset);
  const to = last && offset <= last.end ? last.end : nl < 0 ? text.length : nl;
  const { toks: all, comments } = tokenize(text.slice(from, to), dialect);
  const shift = (x: { start: number; end: number }) => {
    x.start += from;
    x.end += from;
  };
  all.forEach(shift);
  comments.forEach(shift);
  if (
    comments.some(
      (c) =>
        offset > c.start && (offset < c.end || (c.open && offset <= c.end)),
    )
  ) {
    return NONE;
  }
  const ended =
    last &&
    offset > last.end &&
    all.some((t) => t.start >= last.end && t.end <= offset);
  const stmt = ended ? undefined : last;
  const toks = stmt
    ? all.filter((t) => t.start >= stmt.start && t.end <= stmt.end)
    : [];

  const cur = toks.findIndex(
    (t) =>
      t.start < offset &&
      (t.type === "word" || t.type === "string" || t.type === "tick") &&
      (offset < t.end || t.open || (t.type === "word" && offset === t.end)),
  );
  if (cur >= 0 && toks[cur].type === "string") return NONE;
  const at: At =
    cur >= 0
      ? {
          from: toks[cur].start,
          to: toks[cur].end,
          tick: toks[cur].type === "tick",
        }
      : { from: offset, to: offset, tick: false };
  // Tokens before the word being typed.
  let i = cur >= 0 ? cur : toks.filter((t) => t.end <= offset).length;

  // `x.` and `x.y.` in front of the word.
  const parts: string[] = [];
  while (i >= 2 && toks[i - 1].text === "." && isPart(toks[i - 2])) {
    parts.unshift(toks[i - 2].text);
    i -= 2;
  }
  const refs = tableRefs(toks);
  const { kw, idx, open } = clauseBefore(toks, i);

  if (kw === "USE") {
    return idx === i - 1 && parts.length === 0
      ? { kind: "database", ...at }
      : NONE;
  }
  if (TABLE_CLAUSES.has(kw)) {
    if (kw === "INTO" && open > idx) {
      // `INSERT INTO t (a, ` / `INTO shop.t (`: the table's columns.
      const named = toks.slice(idx + 1, open);
      const qualified = named.length === 3 && named[1].text === ".";
      const isRef = qualified || (named.length === 1 && isPart(named[0]));
      return isRef && isPart(named[named.length - 1]) && parts.length === 0
        ? {
            kind: "insertColumns",
            table: qualified
              ? { db: named[0].text, table: named[2].text }
              : { table: named[0].text },
            ...at,
          }
        : NONE;
    }
    // `… ON DUPLICATE KEY UPDATE col = …` assigns columns; `… FOR UPDATE` locks rows.
    if (kw === "UPDATE" && upper(toks[idx - 1]) === "FOR") return NONE;
    if (kw === "UPDATE" && upper(toks[idx - 1]) === "KEY") {
      return { kind: "expr", tables: refs, ...at };
    }
    if (open >= 0) return NONE;
    let start = idx + 1;
    while (MODIFIERS.has(upper(toks[start]))) start++;
    const afterKeyword = start >= i;
    const afterComma =
      toks[i - 1]?.text === "," && (kw === "FROM" || kw === "UPDATE");
    if (!afterKeyword && !afterComma) return { kind: "keyword", ...at };
    // Naming a new table: nothing to pick from.
    if (kw === "TABLE" && upper(toks[idx - 1]) === "CREATE") return NONE;
    if (parts.length > 1) return NONE;
    return { kind: "table", db: parts[0], ...at };
  }
  if (kw === "LIMIT" || kw === "OFFSET") return NONE;
  if (parts.length > 0)
    return { kind: "qualified", parts, tables: refs, ...at };
  return { kind: "expr", tables: kw === "VALUES" ? [] : refs, ...at };
}

interface SchemaTable {
  name: string;
  schema?: string;
}

/**
 * The PostgreSQL tables completion offers, each with the names to write: with no `schema`, `public`
 * tables by name and the others as `schema.table`; after `schema.`, that schema's tables by name.
 * `home`, the tab's default schema, comes first in the search path: its tables go by name too, and
 * hide a `public` table of the same name, which then needs its schema.
 */
export function pgTables<T extends SchemaTable>(
  tables: T[],
  schema?: string,
  home?: string,
): { table: T; names: string[] }[] {
  const wanted = schema?.toLowerCase();
  const first = home?.toLowerCase();
  const hidden = new Set(
    tables
      .filter((t) => (t.schema ?? "public").toLowerCase() === first)
      .map((t) => t.name.toLowerCase()),
  );
  return tables.flatMap((table) => {
    const own = table.schema ?? "public";
    if (wanted !== undefined) {
      return own.toLowerCase() === wanted
        ? [{ table, names: [table.name] }]
        : [];
    }
    const bare =
      own.toLowerCase() === first ||
      (own === "public" && !hidden.has(table.name.toLowerCase()));
    return [{ table, names: bare ? [table.name] : [own, table.name] }];
  });
}

/** The PostgreSQL table `ref` names (`db` is its schema); a bare name is looked up in `home`, the tab's default schema, then in `public`, as the search path does. */
export function pgTableFor<T extends SchemaTable>(
  tables: T[],
  ref: TableRef,
  home?: string,
): T | undefined {
  const name = ref.table.toLowerCase();
  const schema = ref.db?.toLowerCase();
  const named = tables.filter(
    (t) =>
      t.name.toLowerCase() === name &&
      (schema === undefined || (t.schema ?? "public").toLowerCase() === schema),
  );
  const inSchema = (s: string | undefined) => (t: T) =>
    s !== undefined && (t.schema ?? "public").toLowerCase() === s.toLowerCase();
  return (
    named.find(inSchema(home)) ?? named.find(inSchema("public")) ?? named[0]
  );
}
