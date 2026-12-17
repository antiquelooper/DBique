import { api } from "../../lib/api";
import type { GridMenuContext } from "../../lib/host";
import { locale, t } from "../../lib/i18n";
import type {
  ColumnSource,
  Condition,
  RowColumn,
  RowStatement,
  TableKeys,
} from "../../lib/types";
import type { MenuEntry } from "../ContextMenu";
import { attempt } from "./attempt";
import {
  cellText,
  toCsv,
  toJson,
  toMarkdown,
  toTsv,
  tsvRows,
} from "./mysql-copy";

/** Rows a filter or key lookup opens with. */
const LOOKUP_LIMIT = 100;

/** A table as the menu names it: `db` is MySQL's database or PostgreSQL's database, `schema` PostgreSQL's schema. */
export interface TableRef {
  db: string;
  schema?: string | null;
  table: string;
}

/** What differs between the engines that share this menu: the backend commands, and how a foreign key names its table. */
export interface GridEngine {
  keys: (connId: string, table: TableRef) => Promise<TableKeys>;
  whereSql: (
    table: TableRef,
    conditions: Condition[],
    limit: number,
  ) => Promise<string>;
  rowSql: (
    connId: string,
    statement: RowStatement,
    table: TableRef | null,
    columns: RowColumn[],
    rows: unknown[][],
  ) => Promise<string>;
  /** The table a key of `from` names: `refSchema` is a MySQL database, a PostgreSQL schema of the same database. */
  referenced: (from: TableRef, refSchema: string, table: string) => TableRef;
  /** What makes two column names the same: MySQL's ignore case, PostgreSQL's do not. */
  fold: (name: string) => string;
}

export const mysqlGrid: GridEngine = {
  keys: (connId, t) => api.mysqlTableKeys(connId, t.db, t.table),
  whereSql: (t, conditions, limit) =>
    api.mysqlWhereSql(t.db, t.table, conditions, limit),
  rowSql: (connId, statement, t, columns, rows) =>
    api.mysqlRowSql(
      connId,
      statement,
      t?.db ?? null,
      t?.table ?? null,
      columns,
      rows,
    ),
  referenced: (_from, refSchema, table) => ({ db: refSchema, table }),
  fold: (name) => name.toLowerCase(),
};

/** A column that comes straight from a base table column; `alias` tells a self join's sides apart. */
interface Origin {
  db: string;
  schema?: string | null;
  table: string;
  alias: string | null;
  column: string;
  kind: ColumnSource["kind"];
}

const originOf = (s: ColumnSource | undefined): Origin | null =>
  s?.db && s.table && s.column
    ? {
        db: s.db,
        schema: s.schema ?? null,
        table: s.table,
        alias: s.alias,
        column: s.column,
        kind: s.kind,
      }
    : null;

/** Whether `s` is a column of the same use of the same table as `here`. */
const sameUse = (s: ColumnSource, here: Origin) =>
  s.db === here.db &&
  (s.schema ?? null) === (here.schema ?? null) &&
  s.table === here.table &&
  s.alias === here.alias;

/**
 * A column with no alias (PostgreSQL and SQLite name none) that the result holds twice: the two
 * sides of a self join look like one use of the table, so no row of the result can be tied to one
 * row.
 */
const repeatsUnaliased = (sources: ColumnSource[]) => {
  const seen = new Set<string>();
  return sources.some((s) => {
    if (s.alias !== null || s.column === null) return false;
    const id = [s.db, s.schema, s.table, s.column].join("\0");
    if (seen.has(id)) return true;
    seen.add(id);
    return false;
  });
};

/** The one table every result column comes from, or null (computed columns, several tables, a self join). */
export function singleTable(sources: ColumnSource[] | null): TableRef | null {
  const first = originOf(sources?.[0]);
  if (
    !sources ||
    !first ||
    sources.some((s) => !sameUse(s, first)) ||
    repeatsUnaliased(sources)
  ) {
    return null;
  }
  return {
    db: first.db,
    ...(first.schema ? { schema: first.schema } : {}),
    table: first.table,
  };
}

// Primary and foreign keys per table, read once and kept for a minute. The menu is built
// synchronously, so a cold cache starts the read and the menu shows generic entries (which
// await the read when clicked); the next right-click knows the keys.
const KEYS_TTL_MS = 60_000;
interface CachedKeys {
  at: number;
  promise: Promise<TableKeys>;
  value?: TableKeys;
}
const keyCache = new Map<string, CachedKeys>();

function keysOf(
  engine: GridEngine,
  connId: string,
  from: TableRef,
): CachedKeys {
  const id = `${connId}\0${from.db}\0${from.schema ?? ""}\0${from.table}`;
  const hit = keyCache.get(id);
  if (hit && Date.now() - hit.at < KEYS_TTL_MS) return hit;
  if (keyCache.size > 100) keyCache.clear();
  const entry: CachedKeys = {
    at: Date.now(),
    promise: engine.keys(connId, from),
  };
  entry.promise.then(
    (value) => {
      entry.value = value;
    },
    () => keyCache.delete(id),
  );
  keyCache.set(id, entry);
  return entry;
}

const sameName = (engine: GridEngine, a: string, b: string) =>
  engine.fold(a) === engine.fold(b);

/** Whether the result holds all `columns` of the clicked column's table. */
const includes = (
  ctx: GridMenuContext,
  engine: GridEngine,
  here: Origin,
  columns: string[],
) =>
  columns.every((c) =>
    ctx.result.sources?.some(
      (s) =>
        sameUse(s, here) && s.column !== null && sameName(engine, s.column, c),
    ),
  );

/**
 * `target[i] = value of this row's column source[i]` of the clicked column's table; a string
 * says why that cannot be built (the result lacks a column, a value is NULL, or the column is
 * there twice with no alias to say which use of the table each is).
 */
export function lookup(
  ctx: GridMenuContext,
  engine: GridEngine,
  here: Origin,
  source: string[],
  target: string[],
): Condition[] | string {
  const sources = ctx.result.sources ?? [];
  const conditions: Condition[] = [];
  for (const [i, column] of source.entries()) {
    const found = sources.flatMap((s, at) =>
      sameUse(s, here) &&
      s.column !== null &&
      sameName(engine, s.column, column)
        ? [at]
        : [],
    );
    if (found.length === 0) return t("menus.gridMissingColumn", { column });
    if (found.length > 1 && here.alias === null) {
      return t("pgresults.ambiguousColumn", { column });
    }
    const at = found[0];
    const value = ctx.result.rows[ctx.row][at];
    if (value === null || value === undefined)
      return t("menus.gridIsNull", { column });
    conditions.push({
      column: target[i],
      kind: sources[at].kind,
      value,
      negate: false,
    });
  }
  return conditions;
}

/** Runs ``SELECT * FROM schema.table WHERE …`` in a new tab. */
async function open(
  ctx: GridMenuContext,
  engine: GridEngine,
  to: TableRef,
  conditions: Condition[],
  title: string,
) {
  const sql = await engine.whereSql(to, conditions, LOOKUP_LIMIT);
  ctx.host.runQuery(ctx.conn.id, sql, { db: to.db, title });
}

async function follow(ctx: GridMenuContext, engine: GridEngine, here: Origin) {
  const keys = await keysOf(engine, ctx.conn.id, here).promise;
  const fks = keys.foreignKeys.filter((k) =>
    k.columns.some((c) => sameName(engine, c, here.column)),
  );
  if (fks.length === 0) {
    ctx.host.notify(
      t("menus.notForeignKey", { table: here.table, column: here.column }),
    );
    return;
  }
  let fk = fks[0];
  if (fks.length > 1) {
    const picked = await ctx.host.prompt({
      title: t("menus.followTitle"),
      fields: [
        {
          name: "key",
          label: t("menus.followKey"),
          type: "select",
          options: fks.map((k, i) => ({
            value: String(i),
            label: `${k.name} → ${k.refTable} (${k.refColumns.join(", ")})`,
          })),
        },
      ],
      submitLabel: t("menus.followSubmit"),
    });
    if (!picked) return;
    fk = fks[Number(picked.key)];
  }
  const conditions = lookup(ctx, engine, here, fk.columns, fk.refColumns);
  if (typeof conditions === "string") {
    ctx.host.notify(
      t("menus.followCannot", { name: fk.name, reason: conditions }),
      "error",
    );
    return;
  }
  await open(
    ctx,
    engine,
    engine.referenced(here, fk.refSchema, fk.refTable),
    conditions,
    fk.refTable,
  );
}

/** Rows of other tables whose foreign key points at this row. `chosen`: skip the question. */
async function referencing(
  ctx: GridMenuContext,
  engine: GridEngine,
  here: Origin,
  chosen?: TableKeys["referencedBy"][number],
) {
  let key = chosen;
  if (!key) {
    const { referencedBy } = await keysOf(engine, ctx.conn.id, here).promise;
    if (referencedBy.length === 0) {
      ctx.host.notify(t("menus.nothingReferences", { table: here.table }));
      return;
    }
    key = referencedBy[0];
    if (referencedBy.length > 1) {
      const picked = await ctx.host.prompt({
        title: t("menus.referencingTitle"),
        fields: [
          {
            name: "key",
            label: t("menus.referencingTable"),
            type: "select",
            options: referencedBy.map((k, i) => ({
              value: String(i),
              label: `${k.schema}.${k.table} (${k.columns.join(", ")})`,
            })),
          },
        ],
        submitLabel: t("menus.referencingOpen"),
      });
      if (!picked) return;
      key = referencedBy[Number(picked.key)];
    }
  }
  const conditions = lookup(ctx, engine, here, key.refColumns, key.columns);
  if (typeof conditions === "string") {
    ctx.host.notify(
      t("menus.referencingCannot", { reason: conditions }),
      "error",
    );
    return;
  }
  await open(
    ctx,
    engine,
    engine.referenced(here, key.schema, key.table),
    conditions,
    key.table,
  );
}

const num = (n: number) => n.toLocaleString(locale());

/**
 * Copy submenu entries for `rows` of the result, named `what` in the notice. UPDATE and DELETE
 * need the one table (and its key) the rows come from, so they are offered for `table` only.
 */
function copyFormats(
  ctx: GridMenuContext,
  engine: GridEngine,
  what: string,
  rows: unknown[][],
  columns: RowColumn[],
  table: TableRef | null,
  withWrites: boolean,
): MenuEntry[] {
  const { host, result } = ctx;
  const names = result.columns;
  const copy = (text: string, form: string) =>
    host.copy(text, t("menus.copyAs", { what, form }));
  const sql = (statement: RowStatement): MenuEntry => ({
    label: `SQL ${statement.toUpperCase()}`,
    onSelect: attempt(
      host,
      async () =>
        copy(
          await engine.rowSql(ctx.conn.id, statement, table, columns, rows),
          `SQL ${statement.toUpperCase()}`,
        ),
      t("menus.copyFailed"),
    ),
  });
  return [
    { label: "TSV", onSelect: () => copy(toTsv(names, rows), "TSV") },
    { label: "CSV", onSelect: () => copy(toCsv(names, rows), "CSV") },
    { label: "JSON", onSelect: () => copy(toJson(names, rows), "JSON") },
    {
      label: t("menus.markdownTable"),
      onSelect: () => copy(toMarkdown(names, rows), "Markdown"),
    },
    sql("insert"),
    ...(table && withWrites ? [sql("update"), sql("delete")] : []),
  ];
}

/** Right-click on a result cell or header of a MySQL result. */
export const mysqlGridMenu = (ctx: GridMenuContext): MenuEntry[] =>
  gridMenu(ctx, mysqlGrid);

/** Right-click on a result cell or header. */
export function gridMenu(
  ctx: GridMenuContext,
  engine: GridEngine,
): MenuEntry[] {
  const { conn, host, result, row, col } = ctx;
  const sources = result.sources;
  const header = row < 0;
  const single = singleTable(sources);
  // Column names of the base table where there is one: what INSERT/UPDATE/DELETE are about.
  const columns: RowColumn[] = result.columns.map((name, i) => ({
    name: sources?.[i]?.column ?? name,
    kind: sources?.[i]?.kind ?? "text",
  }));
  const here = originOf(sources?.[col]);

  const picked = [...ctx.rows].sort((a, b) => a - b);
  const rowCount = header ? result.rows.length : picked.length;
  const chosenRows = header ? result.rows : picked.map((i) => result.rows[i]);
  const rowsWhat = header
    ? t("menus.theResult")
    : t(rowCount === 1 ? "menus.rowOne" : "menus.rowMany", {
        n: num(rowCount),
      });
  const cols = [...ctx.cols].sort((a, b) => a - b);
  const colNames = cols.map((c) => result.columns[c]).join(", ");

  // A header copies its columns; a cell copies itself, its selection and its rows.
  const copy: MenuEntry[] = header
    ? [
        {
          label: t(cols.length === 1 ? "menus.colNameOne" : "menus.colNames"),
          onSelect: () => host.copy(colNames, t("menus.columnNames")),
        },
        {
          label: t("menus.colValues"),
          onSelect: () =>
            host.copy(
              tsvRows(result.rows.map((r) => cols.map((c) => r[c]))),
              t("menus.valuesOf", { names: colNames }),
            ),
        },
        {
          label: t("menus.gridResultAs"),
          items: copyFormats(
            ctx,
            engine,
            rowsWhat,
            chosenRows,
            columns,
            single,
            false,
          ),
        },
      ]
    : [
        ctx.range && picked.length * cols.length > 1
          ? {
              label: t("menus.selectedCells"),
              onSelect: () =>
                host.copy(
                  tsvRows(
                    picked.map((r) => cols.map((c) => result.rows[r][c])),
                  ),
                  t("menus.cellsWhat", { n: num(picked.length * cols.length) }),
                ),
            }
          : {
              label: t("menus.gridValue"),
              onSelect: () =>
                host.copy(
                  cellText(result.rows[row][col]),
                  t("menus.whatValue"),
                ),
            },
        {
          label:
            rowCount === 1
              ? t("menus.gridRow")
              : t("menus.gridRows", { n: num(rowCount) }),
          onSelect: () => host.copy(tsvRows(chosenRows), rowsWhat),
        },
        {
          label:
            rowCount === 1
              ? t("menus.gridRowAs")
              : t("menus.gridRowsAs", { n: num(rowCount) }),
          items: copyFormats(
            ctx,
            engine,
            rowsWhat,
            chosenRows,
            columns,
            single,
            true,
          ),
        },
      ];

  const keys = here && keysOf(engine, conn.id, here);
  const known = keys?.value;
  const rowActions: MenuEntry[] = [];
  if (here && !header) {
    const filter = (negate: boolean) =>
      attempt(
        host,
        async () => {
          const value = result.rows[row][col];
          const shown = cellText(value);
          await open(
            ctx,
            engine,
            here,
            [{ column: here.column, kind: here.kind, value, negate }],
            `${here.table} · ${here.column} ${negate ? "≠" : "="} ${shown.length > 24 ? `${shown.slice(0, 24)}…` : shown}`,
          );
        },
        t("menus.filterFailed"),
      );
    rowActions.push({
      label: t("menus.filter"),
      items: [
        { label: t("menus.filterEq"), onSelect: filter(false) },
        { label: t("menus.filterNe"), onSelect: filter(true) },
      ],
    });
    if (
      !known ||
      known.foreignKeys.some((k) =>
        k.columns.some((c) => sameName(engine, c, here.column)),
      )
    ) {
      rowActions.push({
        label: t("menus.followTitle"),
        onSelect: attempt(
          host,
          () => follow(ctx, engine, here),
          t("menus.followFailed"),
        ),
      });
    }
    if (!known) {
      rowActions.push({
        label: t("menus.referencingMore"),
        onSelect: attempt(
          host,
          () => referencing(ctx, engine, here),
          t("menus.referencingFailed"),
        ),
      });
    } else {
      // Only tables whose referenced columns are in the result can be looked up from here.
      const usable = known.referencedBy.filter((k) =>
        includes(ctx, engine, here, k.refColumns),
      );
      if (usable.length > 0) {
        rowActions.push({
          label: t("menus.referencingTitle"),
          items: usable.map((k) => ({
            label: `${k.schema}.${k.table} (${k.columns.join(", ")})`,
            onSelect: attempt(
              host,
              () => referencing(ctx, engine, here, k),
              t("menus.referencingFailed"),
            ),
          })),
        });
      }
    }
  }

  return [
    { label: t("common.copy"), items: copy },
    ...(rowActions.length > 0 ? ["separator" as const, ...rowActions] : []),
  ];
}
