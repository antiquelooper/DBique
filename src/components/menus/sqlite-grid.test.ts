// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { setImmediate as settle } from "node:timers/promises";
import { api } from "../../lib/api.ts";
import { t } from "../../lib/i18n.ts";
import { sqliteGridMenu } from "./sqlite-grid.ts";

// SELECT id, customer_id, note FROM orders: SQLite names the table, never an alias.
const col = (column: string, kind: "number" | "text") => ({
  db: "main",
  schema: null,
  table: "orders",
  alias: null,
  column,
  kind,
});
const sources = [
  col("id", "number"),
  col("customer_id", "number"),
  col("note", "text"),
];

type Entry = {
  label: string;
  onSelect?: () => void;
  items?: Entry[];
};

function menu(
  connId: string,
  row: number,
  colIndex: number,
  shown = {
    columns: ["id", "customer_id", "note"],
    rows: [[7, 3, "it's"]],
    sources,
  },
) {
  const copied: string[] = [];
  const opened: unknown[] = [];
  const notices: string[] = [];
  const host = {
    copy: (text: string) => copied.push(text),
    runQuery: (...args: unknown[]) => opened.push(args),
    notify: (message: string) => notices.push(message),
  };
  const entries = sqliteGridMenu({
    conn: { id: connId },
    query: "",
    result: shown,
    row,
    col: colIndex,
    rows: [row],
    cols: [colIndex],
    range: false,
    host,
  } as never) as (Entry | "separator")[];
  const items = entries.filter((e): e is Entry => e !== "separator");
  const find = (label: string, from: Entry[] = items) =>
    from.find((e) => e.label === label);
  return { items, find, copied, opened, notices };
}

const keys = (foreignKeys: unknown[] = [], referencedBy: unknown[] = []) => ({
  primaryKey: ["id"],
  foreignKeys,
  referencedBy,
});

const toCustomers = {
  name: "Customer_ID",
  // SQLite matches names without regard to ASCII case.
  columns: ["Customer_ID"],
  refSchema: "main",
  refTable: "customers",
  refColumns: ["id"],
  onUpdate: "NO ACTION",
  onDelete: "CASCADE",
};

test("copying a row as SQL asks for SQLite text of the origin table", async () => {
  const asked: unknown[][] = [];
  Object.assign(api, {
    sqliteTableKeys: async () => keys(),
    sqliteRowSql: async (...args: unknown[]) => {
      asked.push(args);
      return "UPDATE …;";
    },
  });
  const m = menu("copy", 0, 2);
  const as = m.find(t("menus.gridRowAs"), m.find(t("common.copy"))?.items);
  as?.items?.find((e) => e.label === "SQL UPDATE")?.onSelect?.();
  await settle();
  assert.deepEqual(asked, [
    [
      "copy",
      "update",
      "orders",
      [
        { name: "id", kind: "number" },
        { name: "customer_id", kind: "number" },
        { name: "note", kind: "text" },
      ],
      [[7, 3, "it's"]],
    ],
  ]);
  assert.deepEqual(m.copied, ["UPDATE …;"]);
});

test("a computed column leaves only INSERT, into a placeholder table", async () => {
  const asked: unknown[][] = [];
  Object.assign(api, {
    sqliteRowSql: async (...args: unknown[]) => {
      asked.push(args);
      return "INSERT …;";
    },
  });
  const shown = {
    columns: ["id", "n"],
    rows: [[7, 2]],
    sources: [
      col("id", "number"),
      { ...col("n", "number"), db: null, table: null, column: null },
    ],
  };
  const m = menu("computed", 0, 1, shown);
  const as = m.find(t("menus.gridRowAs"), m.find(t("common.copy"))?.items);
  const labels = as?.items?.map((e) => e.label);
  assert.ok(labels?.includes("SQL INSERT"));
  assert.ok(!labels?.includes("SQL UPDATE") && !labels?.includes("SQL DELETE"));
  as?.items?.find((e) => e.label === "SQL INSERT")?.onSelect?.();
  await settle();
  assert.equal(asked[0][2], null);
});

test("a filter looks the value up in the cell's own table of main", async () => {
  const asked: unknown[][] = [];
  Object.assign(api, {
    sqliteTableKeys: async () => keys(),
    sqliteWhereSql: async (...args: unknown[]) => {
      asked.push(args);
      return "SELECT 1;";
    },
  });
  const m = menu("filter", 0, 2);
  m.find(t("menus.filter"))
    ?.items?.find((e) => e.label === t("menus.filterNe"))
    ?.onSelect?.();
  await settle();
  assert.deepEqual(asked, [
    [
      "orders",
      [{ column: "note", kind: "text", value: "it's", negate: true }],
      100,
    ],
  ]);
  assert.deepEqual(m.opened, [
    ["filter", "SELECT 1;", { db: "main", title: "orders · note ≠ it's" }],
  ]);
});

test("a foreign key opens its table, matching column names without regard to case", async () => {
  const asked: unknown[][] = [];
  Object.assign(api, {
    sqliteTableKeys: async () => keys([toCustomers]),
    sqliteWhereSql: async (...args: unknown[]) => {
      asked.push(args);
      return "SELECT 2;";
    },
  });
  // The first right-click starts reading the keys; the next one knows them.
  menu("follow", 0, 1);
  await settle();
  const m = menu("follow", 0, 1);
  m.find(t("menus.followTitle"))?.onSelect?.();
  await settle();
  assert.deepEqual(asked, [
    [
      "customers",
      [{ column: "id", kind: "number", value: 3, negate: false }],
      100,
    ],
  ]);
  assert.deepEqual(m.opened, [
    ["follow", "SELECT 2;", { db: "main", title: "customers" }],
  ]);
  // A column no foreign key starts from does not offer it.
  assert.equal(menu("follow", 0, 2).find(t("menus.followTitle")), undefined);
});

test("rows of other tables that point at this row open from a submenu", async () => {
  const asked: unknown[][] = [];
  Object.assign(api, {
    sqliteTableKeys: async () =>
      keys(
        [],
        [
          {
            name: "order_id",
            schema: "main",
            table: "items",
            columns: ["order_id"],
            refColumns: ["ID"],
            onUpdate: "NO ACTION",
            onDelete: "CASCADE",
          },
        ],
      ),
    sqliteWhereSql: async (...args: unknown[]) => {
      asked.push(args);
      return "SELECT 3;";
    },
  });
  menu("refs", 0, 0);
  await settle();
  const m = menu("refs", 0, 0);
  m.find(t("menus.referencingTitle"))
    ?.items?.find((e) => e.label === "main.items (order_id)")
    ?.onSelect?.();
  await settle();
  assert.deepEqual(asked, [
    [
      "items",
      [{ column: "order_id", kind: "number", value: 7, negate: false }],
      100,
    ],
  ]);
});

// SELECT a.*, b.* FROM orders a JOIN orders b ON …: the two sides carry identical sources.
const selfJoin = {
  columns: ["id", "customer_id", "note", "id", "customer_id", "note"],
  rows: [[7, 3, "it's", 8, 4, "other"]],
  sources: [...sources, ...sources],
};

test("a self join is not one table: no UPDATE or DELETE copy, and no guessing which side a key means", async () => {
  const asked: unknown[][] = [];
  Object.assign(api, {
    sqliteTableKeys: async () => keys([toCustomers]),
    sqliteWhereSql: async (...args: unknown[]) => {
      asked.push(args);
      return "SELECT 4;";
    },
  });
  const m = menu("self", 0, 4, selfJoin);
  const as = m.find(t("menus.gridRowAs"), m.find(t("common.copy"))?.items);
  const labels = as?.items?.map((e) => e.label);
  assert.ok(labels?.includes("SQL INSERT"));
  assert.ok(!labels?.includes("SQL UPDATE") && !labels?.includes("SQL DELETE"));

  await settle();
  const known = menu("self", 0, 4, selfJoin);
  known.find(t("menus.followTitle"))?.onSelect?.();
  await settle();
  assert.deepEqual(asked, []);
  assert.deepEqual(known.notices.length, 1);
  assert.ok(
    known.notices[0].includes(
      t("pgresults.ambiguousColumn", { column: "Customer_ID" }),
    ),
    known.notices[0],
  );
});
