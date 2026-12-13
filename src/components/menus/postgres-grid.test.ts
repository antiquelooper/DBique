// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { setImmediate as settle } from "node:timers/promises";
import { api } from "../../lib/api.ts";
import { t } from "../../lib/i18n.ts";
import { postgresGridMenu } from "./postgres-grid.ts";

// SELECT id, customer_id, note FROM sales.orders, in database shop.
const col = (column: string, kind: "number" | "text") => ({
  db: "shop",
  schema: "sales",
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
  const entries = postgresGridMenu({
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

test("copying a row as SQL asks for PostgreSQL text of the origin table", async () => {
  const asked: unknown[][] = [];
  Object.assign(api, {
    postgresTableKeys: async () => ({
      primaryKey: ["id"],
      foreignKeys: [],
      referencedBy: [],
    }),
    postgresRowSql: async (...args: unknown[]) => {
      asked.push(args);
      return "INSERT INTO …;";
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
      { database: "shop", schema: "sales", table: "orders" },
      [
        { name: "id", kind: "number" },
        { name: "customer_id", kind: "number" },
        { name: "note", kind: "text" },
      ],
      [[7, 3, "it's"]],
    ],
  ]);
  assert.deepEqual(m.copied, ["INSERT INTO …;"]);
});

test("a filter looks the value up in the cell's own schema and table, in the same database", async () => {
  const asked: unknown[][] = [];
  Object.assign(api, {
    postgresTableKeys: async () => ({
      primaryKey: ["id"],
      foreignKeys: [],
      referencedBy: [],
    }),
    postgresWhereSql: async (...args: unknown[]) => {
      asked.push(args);
      return "SELECT 1;";
    },
  });
  const m = menu("filter", 0, 1);
  m.find(t("menus.filter"))
    ?.items?.find((e) => e.label === t("menus.filterEq"))
    ?.onSelect?.();
  await settle();
  assert.deepEqual(asked, [
    [
      "sales",
      "orders",
      [{ column: "customer_id", kind: "number", value: 3, negate: false }],
      100,
    ],
  ]);
  assert.deepEqual(m.opened, [
    ["filter", "SELECT 1;", { db: "shop", title: "orders · customer_id = 3" }],
  ]);
});

test("a foreign key opens its table in another schema of the same database", async () => {
  const asked: unknown[][] = [];
  Object.assign(api, {
    postgresTableKeys: async () => ({
      primaryKey: ["id"],
      foreignKeys: [
        {
          name: "orders_customer_fk",
          columns: ["customer_id"],
          refSchema: "crm",
          refTable: "customers",
          refColumns: ["id"],
          onUpdate: "NO ACTION",
          onDelete: "NO ACTION",
        },
      ],
      referencedBy: [],
    }),
    postgresWhereSql: async (...args: unknown[]) => {
      asked.push(args);
      return "SELECT 2;";
    },
  });
  // The first right-click starts reading the keys; the next one knows them.
  menu("follow", 0, 1);
  await settle();
  const m = menu("follow", 0, 1);
  assert.ok(m.find(t("menus.followTitle")));
  m.find(t("menus.followTitle"))?.onSelect?.();
  await settle();
  assert.deepEqual(asked, [
    [
      "crm",
      "customers",
      [{ column: "id", kind: "number", value: 3, negate: false }],
      100,
    ],
  ]);
  assert.deepEqual(m.opened, [
    ["follow", "SELECT 2;", { db: "shop", title: "customers" }],
  ]);
  // A column no foreign key starts from does not offer it.
  assert.equal(menu("follow", 0, 2).find(t("menus.followTitle")), undefined);
});

// SELECT a.*, b.* FROM sales.orders a JOIN sales.orders b ON …: PostgreSQL gives no alias, so the
// two sides carry identical sources.
const selfJoin = {
  columns: ["id", "customer_id", "note", "id", "customer_id", "note"],
  rows: [[7, 3, "it's", 8, 4, "other"]],
  sources: [...sources, ...sources],
};

test("a self join is not one table: no UPDATE or DELETE copy, and no guessing which side a key means", async () => {
  const asked: unknown[][] = [];
  Object.assign(api, {
    postgresTableKeys: async () => ({
      primaryKey: ["id"],
      foreignKeys: [
        {
          name: "orders_customer_fk",
          columns: ["customer_id"],
          refSchema: "crm",
          refTable: "customers",
          refColumns: ["id"],
          onUpdate: "NO ACTION",
          onDelete: "NO ACTION",
        },
      ],
      referencedBy: [],
    }),
    postgresWhereSql: async (...args: unknown[]) => {
      asked.push(args);
      return "SELECT 3;";
    },
  });
  const copyLabels = (m: ReturnType<typeof menu>) =>
    m
      .find(t("menus.gridRowAs"), m.find(t("common.copy"))?.items)
      ?.items?.map((e) => e.label);
  // The same menu on the plain result offers them.
  assert.ok(copyLabels(menu("plain", 0, 1))?.includes("SQL UPDATE"));
  const labels = copyLabels(menu("self", 0, 1, selfJoin));
  assert.ok(labels?.includes("SQL INSERT"));
  assert.ok(!labels?.includes("SQL UPDATE") && !labels?.includes("SQL DELETE"));

  // Following customer_id from either side would read one of two columns of the same name.
  menu("self", 0, 1, selfJoin);
  await settle();
  const m = menu("self", 0, 4, selfJoin);
  m.find(t("menus.followTitle"))?.onSelect?.();
  await settle();
  assert.deepEqual(asked, []);
  assert.deepEqual(m.opened, []);
  assert.equal(m.notices.length, 1);
  assert.ok(
    m.notices[0].includes(
      t("pgresults.ambiguousColumn", { column: "customer_id" }),
    ),
    m.notices[0],
  );
  // A filter uses the clicked cell alone, so it stays.
  assert.ok(m.find(t("menus.filter")));
});

test("column names are case-sensitive: a foreign key on Customer_ID is not on customer_id", async () => {
  Object.assign(api, {
    postgresTableKeys: async () => ({
      primaryKey: ["id"],
      foreignKeys: [
        {
          name: "fk",
          columns: ["Customer_ID"],
          refSchema: "crm",
          refTable: "customers",
          refColumns: ["id"],
          onUpdate: "NO ACTION",
          onDelete: "NO ACTION",
        },
      ],
      referencedBy: [],
    }),
  });
  menu("case", 0, 1);
  await settle();
  assert.equal(menu("case", 0, 1).find(t("menus.followTitle")), undefined);
});
