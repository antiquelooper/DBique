import { api } from "../../lib/api";
import type { GridMenuContext, Host } from "../../lib/host";
import { locale, t } from "../../lib/i18n";
import type {
  ColumnSource,
  ColumnStats,
  Condition,
  RowColumn,
  RowStatement,
  TableKeys,
} from "../../lib/types";
import type { MenuEntry } from "../ContextMenu";
import { cellText, toCsv, toJson, toMarkdown, toTsv } from "./mysql-copy";
import { attempt, showInfo } from "./mysql-util";

/** Rows a filter or key lookup opens with. */
const LOOKUP_LIMIT = 100;

/** A column that comes straight from a base table column; `alias` tells a self join's sides apart. */
interface Origin {
  db: string;
  table: string;
  alias: string | null;
  column: string;
  kind: ColumnSource["kind"];
}

const originOf = (s: ColumnSource | undefined): Origin | null =>
  s?.db && s.table && s.column
    ? {
        db: s.db,
        table: s.table,
        alias: s.alias,
        column: s.column,
        kind: s.kind,
      }
    : null;

/** Whether `s` is a column of the same use of the same table as `here`. */
const sameUse = (s: ColumnSource, here: Origin) =>
  s.db === here.db && s.table === here.table && s.alias === here.alias;

/** The one table every result column comes from, or null (computed columns, several tables). */
export function singleTable(
  sources: ColumnSource[] | null,
): { db: string; table: string } | null {
  const first = originOf(sources?.[0]);
  if (!sources || !first || sources.some((s) => !sameUse(s, first))) {
    return null;
  }
  return { db: first.db, table: first.table };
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

function keysOf(connId: string, db: string, table: string): CachedKeys {
  const id = `${connId}\0${db}\0${table}`;
  const hit = keyCache.get(id);
  if (hit && Date.now() - hit.at < KEYS_TTL_MS) return hit;
  if (keyCache.size > 100) keyCache.clear();
  const entry: CachedKeys = {
    at: Date.now(),
    promise: api.mysqlTableKeys(connId, db, table),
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

const sameName = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

/** Whether the result holds all `columns` of the clicked column's table. */
const includes = (ctx: GridMenuContext, here: Origin, columns: string[]) =>
  columns.every((c) =>
    ctx.result.sources?.some(
      (s) => sameUse(s, here) && s.column !== null && sameName(s.column, c),
    ),
  );

/**
 * `target[i] = value of this row's column source[i]` of the clicked column's table; a string
 * says why that cannot be built (the result lacks a column, or a value is NULL).
 */
export function lookup(
  ctx: GridMenuContext,
  here: Origin,
  source: string[],
  target: string[],
): Condition[] | string {
  const sources = ctx.result.sources ?? [];
  const conditions: Condition[] = [];
  for (const [i, column] of source.entries()) {
    const at = sources.findIndex(
      (s) =>
        sameUse(s, here) && s.column !== null && sameName(s.column, column),
    );
    if (at < 0) return t("menus.gridMissingColumn", { column });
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
  schema: string,
  table: string,
  conditions: Condition[],
  title: string,
) {
  const sql = await api.mysqlWhereSql(schema, table, conditions, LOOKUP_LIMIT);
  ctx.host.runQuery(ctx.conn.id, sql, { db: schema, title });
}

async function follow(ctx: GridMenuContext, here: Origin) {
  const keys = await keysOf(ctx.conn.id, here.db, here.table).promise;
  const fks = keys.foreignKeys.filter((k) =>
    k.columns.some((c) => sameName(c, here.column)),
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
  const conditions = lookup(ctx, here, fk.columns, fk.refColumns);
  if (typeof conditions === "string") {
    ctx.host.notify(
      t("menus.followCannot", { name: fk.name, reason: conditions }),
      "error",
    );
    return;
  }
  await open(ctx, fk.refSchema, fk.refTable, conditions, fk.refTable);
}

/** Rows of other tables whose foreign key points at this row. `chosen`: skip the question. */
async function referencing(
  ctx: GridMenuContext,
  here: Origin,
  chosen?: TableKeys["referencedBy"][number],
) {
  let key = chosen;
  if (!key) {
    const { referencedBy } = await keysOf(ctx.conn.id, here.db, here.table)
      .promise;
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
  const conditions = lookup(ctx, here, key.refColumns, key.columns);
  if (typeof conditions === "string") {
    ctx.host.notify(
      t("menus.referencingCannot", { reason: conditions }),
      "error",
    );
    return;
  }
  await open(ctx, key.schema, key.table, conditions, key.table);
}

const num = (n: number) => n.toLocaleString(locale());

const statsText = (s: ColumnStats) =>
  [
    t("menus.statsRows", { n: num(s.total) }),
    t("menus.statsDistinct", { n: num(s.distinct) }),
    t("menus.statsNulls", { n: num(s.nulls) }),
    s.min !== null && t("menus.statsMin", { v: s.min }),
    s.max !== null && t("menus.statsMax", { v: s.max }),
    s.avg !== null && t("menus.statsAvg", { v: s.avg }),
  ]
    .filter(Boolean)
    .join(" · ");

async function columnStats(host: Host, here: Origin, connId: string) {
  const box: { stats?: ColumnStats } = {};
  await host.background(
    t("menus.statsRunning", { name: `${here.table}.${here.column}` }),
    t("menus.statsFailed"),
    async () => {
      box.stats = await api.mysqlColumnStats(
        connId,
        here.db,
        here.table,
        here.column,
      );
      return null;
    },
  );
  if (box.stats) {
    await showInfo(host, `${here.table}.${here.column}`, statsText(box.stats));
  }
}

/**
 * Copy submenu entries for `rows` of the result, named `what` in the notice. UPDATE and DELETE
 * need the one table (and its key) the rows come from, so they are offered for `table` only.
 */
function copyFormats(
  ctx: GridMenuContext,
  what: string,
  rows: unknown[][],
  columns: RowColumn[],
  table: { db: string; table: string } | null,
  withWrites: boolean,
): MenuEntry[] {
  const { host, result } = ctx;
  const names = result.columns;
  const copy = (text: string, form: string) =>
    host.copy(text, t("menus.copyAs", { what, form }));
  const sql = (statement: RowStatement): MenuEntry => ({
    label: `SQL ${statement.toUpperCase()}`,
    onSelect: () =>
      attempt(host, t("menus.copyFailed"), async () =>
        copy(
          await api.mysqlRowSql(
            ctx.conn.id,
            statement,
            table?.db ?? null,
            table?.table ?? null,
            columns,
            rows,
          ),
          `SQL ${statement.toUpperCase()}`,
        ),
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

/** Right-click on a result cell or header. */
export function mysqlGridMenu(ctx: GridMenuContext): MenuEntry[] {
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

  const chosenRows = header
    ? result.rows
    : [...ctx.rows].sort((a, b) => a - b).map((i) => result.rows[i]);
  const rowsWhat = header
    ? t("menus.theResult")
    : t(chosenRows.length === 1 ? "menus.rowOne" : "menus.rowMany", {
        n: num(chosenRows.length),
      });
  const colValues = (cols: number[]) =>
    cols.length === 1
      ? result.rows.map((r) => cellText(r[cols[0]])).join("\n")
      : toTsv(
          cols.map((c) => result.columns[c]),
          result.rows.map((r) => cols.map((c) => r[c])),
        );
  const colNames = ctx.cols.map((c) => result.columns[c]).join(", ");

  const copy: MenuEntry[] = [
    ...(header
      ? []
      : [
          {
            label: t("menus.gridValue"),
            onSelect: () =>
              host.copy(cellText(result.rows[row][col]), t("menus.whatValue")),
          },
        ]),
    {
      label: header
        ? t("menus.gridResultAs")
        : t("menus.gridWhatAs", { what: rowsWhat }),
      items: copyFormats(ctx, rowsWhat, chosenRows, columns, single, !header),
    },
    {
      label: t(
        ctx.cols.length === 1 ? "menus.colValuesOne" : "menus.colValuesMany",
      ),
      onSelect: () =>
        host.copy(
          colValues(ctx.cols),
          t("menus.valuesOf", { names: colNames }),
        ),
    },
    {
      label: t(
        ctx.cols.length === 1 ? "menus.colNamesOne" : "menus.colNamesMany",
      ),
      onSelect: () => host.copy(colNames, t("menus.columnNames")),
    },
  ];

  const keys = here && keysOf(conn.id, here.db, here.table);
  const known = keys?.value;
  const rowActions: MenuEntry[] = [];
  if (here && !header) {
    const filter = (negate: boolean) =>
      attempt(host, t("menus.filterFailed"), async () => {
        const value = result.rows[row][col];
        const shown = cellText(value);
        await open(
          ctx,
          here.db,
          here.table,
          [{ column: here.column, kind: here.kind, value, negate }],
          `${here.table} · ${here.column} ${negate ? "≠" : "="} ${shown.length > 24 ? `${shown.slice(0, 24)}…` : shown}`,
        );
      });
    rowActions.push({
      label: t("menus.filter"),
      items: [
        { label: t("menus.filterEq"), onSelect: () => filter(false) },
        { label: t("menus.filterNe"), onSelect: () => filter(true) },
      ],
    });
    if (
      !known ||
      known.foreignKeys.some((k) =>
        k.columns.some((c) => sameName(c, here.column)),
      )
    ) {
      rowActions.push({
        label: t("menus.followTitle"),
        onSelect: () =>
          attempt(host, t("menus.followFailed"), () => follow(ctx, here)),
      });
    }
    if (!known) {
      rowActions.push({
        label: t("menus.referencingMore"),
        onSelect: () =>
          attempt(host, t("menus.referencingFailed"), () =>
            referencing(ctx, here),
          ),
      });
    } else {
      // Only tables whose referenced columns are in the result can be looked up from here.
      const usable = known.referencedBy.filter((k) =>
        includes(ctx, here, k.refColumns),
      );
      if (usable.length > 0) {
        rowActions.push({
          label: t("menus.referencingTitle"),
          items: usable.map((k) => ({
            label: `${k.schema}.${k.table} (${k.columns.join(", ")})`,
            onSelect: () =>
              attempt(host, t("menus.referencingFailed"), () =>
                referencing(ctx, here, k),
              ),
          })),
        });
      }
    }
  }

  // Statistics are about the column, so only its header offers them.
  const tools: MenuEntry[] =
    here && header
      ? [
          {
            label: t("menus.statsItem"),
            onSelect: () =>
              attempt(host, t("menus.statsFailed"), () =>
                columnStats(host, here, conn.id),
              ),
          },
        ]
      : [];

  return [
    { label: t("common.copy"), items: copy },
    ...(rowActions.length > 0 ? ["separator" as const, ...rowActions] : []),
    ...(tools.length > 0 ? ["separator" as const, ...tools] : []),
  ];
}
