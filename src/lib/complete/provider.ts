import type * as monacoApi from "monaco-editor/editor";
import type { editor, IRange, languages } from "monaco-editor/editor";
import { type TextKey, t } from "../i18n";
import type { Kind } from "../types";
import { collectionsOf, databasesOf, fieldsOf, tablesOf } from "./cache";
import { type KeyKind, type MongoContext, mongoContext } from "./mongo";
import {
  pgTableFor,
  pgTables,
  type SqlContext,
  type SqlDialect,
  sqlContext,
  type TableRef,
} from "./sql";
import {
  COLLECTION_METHODS,
  CURSOR_METHODS,
  DB_METHODS,
  FIELD_OPERATORS,
  MARIADB_FUNCTIONS,
  MARIADB_KEYWORDS,
  PG_FUNCTIONS,
  PG_KEYWORDS,
  PIPELINE_STAGES,
  QUERY_OPERATORS,
  SQL_FUNCTIONS,
  SQL_KEYWORDS,
  SQLITE_FUNCTIONS,
  SQLITE_KEYWORDS,
  UPDATE_OPERATORS,
} from "./words";

// Monaco completion for query tabs: the pure context functions say what is being
// completed, the cache supplies the names.

/** What a query tab's editor completes against. */
export interface CompletionTarget {
  connId: string;
  kind: Kind;
  /** The tab's current database (Redis: unused). */
  db: string | null;
  /** PostgreSQL: the tab's default schema, first in its `search_path`; its tables go by bare name. */
  schema?: string | null;
}

type Monaco = typeof monacoApi;
type Item = languages.CompletionItem;

const reserved = (keywords: string[]) =>
  new Set(keywords.filter((k) => !k.includes(" ")).map((k) => k.toUpperCase()));
const WORDS: Record<
  SqlDialect,
  { keywords: string[]; functions: string[]; reserved: Set<string> }
> = {
  mysql: {
    keywords: SQL_KEYWORDS,
    functions: SQL_FUNCTIONS,
    reserved: reserved(SQL_KEYWORDS),
  },
  mariadb: {
    keywords: MARIADB_KEYWORDS,
    functions: MARIADB_FUNCTIONS,
    reserved: reserved(MARIADB_KEYWORDS),
  },
  sqlite: {
    keywords: SQLITE_KEYWORDS,
    functions: SQLITE_FUNCTIONS,
    reserved: reserved(SQLITE_KEYWORDS),
  },
  postgres: {
    keywords: PG_KEYWORDS,
    functions: PG_FUNCTIONS,
    reserved: reserved(PG_KEYWORDS),
  },
};

const CLOSE: Record<string, string> = { "`": "`", '"': '"', "[": "]" };

/**
 * A table or column name as SQL text: in the quote the user opened (`open`), else quoted the
 * engine's way when it is not a plain word or is a keyword.
 */
function sqlName(name: string, open: string | null, dialect: SqlDialect) {
  // PostgreSQL folds an unquoted name to lower case, so any capital needs quotes.
  const plain =
    dialect === "postgres" ? /^[a-z_][a-z0-9_$]*$/ : /^[A-Za-z_][\w$]*$/;
  if (
    open === null &&
    plain.test(name) &&
    !WORDS[dialect].reserved.has(name.toUpperCase())
  ) {
    return name;
  }
  const q = open ?? (dialect === "mysql" || dialect === "mariadb" ? "`" : '"');
  const close = CLOSE[q];
  // `[…]` has no escape for `]`.
  return `${q}${q === "[" ? name : name.split(close).join(close + close)}${close}`;
}

const KEY_LISTS: Record<Exclude<KeyKind, "field">, [string[], TextKey]> = {
  queryOp: [QUERY_OPERATORS, "complete.queryOp"],
  cmpOp: [FIELD_OPERATORS, "complete.cmpOp"],
  updateOp: [UPDATE_OPERATORS, "complete.updateOp"],
  stage: [PIPELINE_STAGES, "complete.stage"],
};

/** A name as the key of an object: bare where the shell allows, quoted in JSON. */
const keyText = (name: string, quoted: boolean, json: boolean) =>
  quoted || (!json && /^[A-Za-z_$][\w$]*$/.test(name)) ? name : `"${name}"`;

/**
 * Field paths a query can use. `[]` marks array elements, which a query path leaves out (`items[].sku`
 * is `items.sku`), and `tags[]` is the element type of the `tags` array, which the array's own entry
 * describes better, so those come last.
 */
const queryPaths = (fields: { path: string; types: [string, number][] }[]) => {
  const seen = new Map<string, string>();
  const bare = (f: { path: string }) => !f.path.endsWith("[]");
  for (const f of [...fields.filter(bare), ...fields.filter((f) => !bare(f))]) {
    const path = f.path.replace(/\[\]/g, "");
    if (path && !seen.has(path)) {
      seen.set(path, f.types.map(([type]) => type).join(" | "));
    }
  }
  return seen;
};

class Builder {
  constructor(
    private monaco: Monaco,
    private model: editor.ITextModel,
    private caret: number,
  ) {}

  range(from: number, to: number): { insert: IRange; replace: IRange } {
    const pos = (offset: number) => this.model.getPositionAt(offset);
    const caret = pos(this.caret);
    const start = pos(from);
    const end = pos(to);
    const of = (line: number, column: number): IRange => ({
      startLineNumber: start.lineNumber,
      startColumn: start.column,
      endLineNumber: line,
      endColumn: column,
    });
    return {
      insert: of(caret.lineNumber, caret.column),
      replace: of(end.lineNumber, end.column),
    };
  }

  kind(name: keyof typeof languages.CompletionItemKind) {
    return this.monaco.languages.CompletionItemKind[name];
  }

  snippet(call: string) {
    return {
      insertText: `${call}($0)`,
      insertTextRules:
        this.monaco.languages.CompletionItemInsertTextRule.InsertAsSnippet,
    };
  }
}

/** Keywords and functions follow the case the user is typing in. */
const wordsFor = (typed: string, words: string[]) =>
  /[a-z]/.test(typed) && !/[A-Z]/.test(typed)
    ? words.map((w) => w.toLowerCase())
    : words;

async function sqlItems(
  b: Builder,
  ctx: SqlContext,
  target: CompletionTarget,
  typed: string,
  dialect: SqlDialect,
): Promise<Item[]> {
  if (ctx.kind === "none") return [];
  const range = b.range(ctx.from, ctx.to);
  const { connId } = target;
  const pg = dialect === "postgres";
  // SQLite: `main`; the connection's attached databases complete like MySQL's (`logs.`), files a
  // statement attached are not known.
  const home = target.db ?? (dialect === "sqlite" ? "main" : null);
  // A quoted name being typed starts with its quote.
  const open = ctx.tick ? typed[0] : null;

  const keywords = (): Item[] =>
    wordsFor(typed, WORDS[dialect].keywords).map((label) => ({
      label,
      kind: b.kind("Keyword"),
      insertText: label,
      range,
      sortText: `1${label}`,
    }));
  const functions = (): Item[] =>
    wordsFor(typed, WORDS[dialect].functions).map((label) => ({
      label,
      kind: b.kind("Function"),
      detail: t("complete.function"),
      ...b.snippet(label),
      range,
      sortText: `2${label}`,
    }));
  /** `names`: a name, or a PostgreSQL schema and table, each quoted on its own. */
  const named = (
    names: string[],
    kind: Item["kind"],
    detail: string,
    sort: string,
  ): Item => {
    const label = names.join(".");
    return {
      label,
      kind,
      detail,
      insertText: names.map((n) => sqlName(n, open, dialect)).join("."),
      filterText: open ? `${open}${label}` : label,
      range,
      sortText: `${sort}${label}`,
    };
  };
  /** The tables of `db`; PostgreSQL: of `schema` when given, see `pgTables`. */
  const tablesIn = async (
    db: string | null,
    schema?: string,
  ): Promise<Item[]> => {
    if (db === null) return [];
    const { tables } = await tablesOf(connId, db);
    return (
      pg
        ? pgTables(tables, schema, target.schema ?? undefined)
        : tables.map((table) => ({ table, names: [table.name] }))
    ).map(({ table, names }) =>
      named(names, b.kind("Struct"), t(`complete.${table.kind}`), "0"),
    );
  };
  /** MariaDB: what NEXTVAL() and NEXT VALUE FOR take. */
  const sequences = async (): Promise<Item[]> =>
    home === null
      ? []
      : (await tablesOf(connId, home)).tables
          .filter((table) => table.kind === "sequence")
          .map((table) =>
            named([table.name], b.kind("Struct"), t("complete.sequence"), "0"),
          );
  const databases = async (): Promise<Item[]> =>
    (await databasesOf(connId)).map((name) =>
      named([name], b.kind("Module"), t("complete.database"), "1"),
    );
  /** The columns of a table the statement names; none when it is not in the schema. */
  const columnsOf = async (ref: TableRef, label = false): Promise<Item[]> => {
    // PostgreSQL qualifies a table with its schema, always in the tab's database.
    const db = pg ? home : (ref.db ?? home);
    if (db === null) return [];
    const { tables } = await tablesOf(connId, db);
    const wanted = ref.table.toLowerCase();
    const table = pg
      ? pgTableFor(tables, ref, target.schema ?? undefined)
      : tables.find((candidate) => candidate.name.toLowerCase() === wanted);
    return (table?.columns ?? []).map((c) =>
      named(
        [c.name],
        b.kind("Field"),
        label ? `${c.type} · ${ref.alias ?? ref.table}` : c.type,
        "0",
      ),
    );
  };

  switch (ctx.kind) {
    case "keyword":
      return keywords();
    case "database":
      return databases();
    case "table":
      // PostgreSQL names no other database in a statement: `x.` is a schema.
      if (pg) return tablesIn(home, ctx.db);
      return ctx.db !== undefined
        ? tablesIn(ctx.db)
        : [...(await tablesIn(home)), ...(await databases())];
    case "insertColumns":
      return columnsOf(ctx.table);
    case "expr": {
      const columns = await Promise.all(
        ctx.tables.map((t) => columnsOf(t, ctx.tables.length > 1)),
      );
      return [
        ...columns.flat(),
        ...(dialect === "mariadb" ? await sequences() : []),
        ...keywords(),
        ...functions(),
      ];
    }
    case "qualified": {
      const [first, second] = ctx.parts;
      if (ctx.parts.length === 2) {
        return columnsOf({ db: first, table: second });
      }
      const q = first.toLowerCase();
      const ref = ctx.tables.find((t) => t.alias?.toLowerCase() === q) ??
        ctx.tables.find((t) => !t.alias && t.table.toLowerCase() === q) ?? {
          table: first,
        };
      const columns = await columnsOf(ref);
      if (columns.length > 0) return columns;
      // Not a table: a database (PostgreSQL: a schema), whose tables follow the dot.
      if (pg) return tablesIn(home, first);
      return (await databasesOf(connId)).some((d) => d.toLowerCase() === q)
        ? tablesIn(first)
        : [];
    }
  }
}

async function mongoItems(
  b: Builder,
  ctx: MongoContext,
  target: CompletionTarget,
): Promise<Item[]> {
  if (ctx.kind === "none") return [];
  const range = b.range(ctx.from, ctx.to);
  const { connId, db } = target;
  const method = (name: string, detail: string): Item => ({
    label: name,
    kind: b.kind("Method"),
    detail,
    ...b.snippet(name),
    range,
  });
  const collections = async () =>
    db === null ? [] : await collectionsOf(connId, db);
  const fields = async (collection: string | null) =>
    db === null || collection === null
      ? new Map<string, string>()
      : queryPaths((await fieldsOf(connId, db, collection)).fields);

  switch (ctx.kind) {
    case "collection":
      return (await collections()).map((name) => ({
        label: name,
        kind: b.kind("Struct"),
        detail: t("complete.collection"),
        insertText: name,
        range,
      }));
    case "dbMember":
      return [
        ...(await collections()).map(
          (name): Item => ({
            label: name,
            kind: b.kind("Struct"),
            detail: t("complete.collection"),
            // A name the shell cannot write after a dot goes through getCollection.
            insertText: /^[A-Za-z_$][\w$]*$/.test(name)
              ? name
              : `getCollection(${JSON.stringify(name)})`,
            filterText: name,
            range,
            sortText: `0${name}`,
          }),
        ),
        ...DB_METHODS.map((name) => method(name, t("complete.dbMethod"))),
      ];
    case "method":
      return (ctx.cursor ? CURSOR_METHODS : COLLECTION_METHODS).map((name) =>
        method(
          name,
          t(ctx.cursor ? "complete.cursorMethod" : "complete.collectionMethod"),
        ),
      );
    case "fieldRef":
      return [...(await fields(ctx.collection))].map(([path, type]) => ({
        label: `$${path}`,
        kind: b.kind("Field"),
        detail: type,
        insertText: `$${path}`,
        range,
      }));
    case "key": {
      const items: Item[] = [];
      for (const offer of ctx.offer) {
        if (offer === "field") {
          for (const [path, type] of await fields(ctx.collection)) {
            items.push({
              label: path,
              kind: b.kind("Field"),
              detail: type,
              insertText: keyText(path, ctx.quoted, ctx.json),
              filterText: path,
              range,
              sortText: `0${path}`,
            });
          }
        } else {
          const [names, detailKey] = KEY_LISTS[offer];
          for (const name of names) {
            items.push({
              label: name,
              kind: b.kind("Operator"),
              detail: t(detailKey),
              insertText: keyText(name, ctx.quoted, ctx.json),
              filterText: name,
              range,
              sortText: `1${name}`,
            });
          }
        }
      }
      return items;
    }
  }
}

/**
 * Registers the completion provider for the languages query tabs use; `lookup` says whether a
 * model is a query tab and what it queries. Each language gets its own registration: Monaco asks
 * the providers of the best-matching group only, and `"*"` would never be asked in JSON, whose
 * language service answers first.
 */
export function registerCompletion(
  monaco: Monaco,
  languageIds: string[],
  lookup: (model: editor.ITextModel) => CompletionTarget | undefined,
) {
  const provider: languages.CompletionItemProvider = {
    triggerCharacters: [".", '"', "'", "`", "$", " "],
    async provideCompletionItems(model, position, context) {
      const target = lookup(model);
      if (!target || target.kind === "redis") {
        return { suggestions: [] };
      }
      const text = model.getValue();
      const offset = model.getOffsetAt(position);
      const b = new Builder(monaco, model, offset);
      try {
        if (target.kind === "mongodb") {
          return {
            suggestions: await mongoItems(
              b,
              mongoContext(text, offset),
              target,
            ),
          };
        }
        const dialect = target.kind;
        const ctx = sqlContext(text, offset, dialect);
        // A space asks only where a name is expected (after FROM, JOIN, USE …), not after every word.
        if (
          context.triggerCharacter === " " &&
          ctx.kind !== "table" &&
          ctx.kind !== "database"
        ) {
          return { suggestions: [] };
        }
        const typed = ctx.kind === "none" ? "" : text.slice(ctx.from, offset);
        return { suggestions: await sqlItems(b, ctx, target, typed, dialect) };
      } catch {
        // The schema could not be read (no connection yet): suggest nothing rather than an error.
        return { suggestions: [] };
      }
    },
  };
  for (const language of new Set(languageIds)) {
    monaco.languages.registerCompletionItemProvider(language, provider);
  }
}
