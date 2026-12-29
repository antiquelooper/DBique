// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { api } from "../../lib/api.ts";
import { NO_CHANGES, setCell } from "../../lib/editing.ts";
import { t } from "../../lib/i18n.ts";
import type { MysqlRowEdit } from "../../lib/types.ts";
import { mysqlEditing } from "./mysql.ts";

const source = (
  column: string,
  kind: "number" | "text" | "binary",
  table = "t",
) => ({
  db: "d",
  table,
  alias: table,
  column,
  kind,
});

// Stubs the two lookups prepare() makes and records what preview() sends.
async function prepare(
  sources: ReturnType<typeof source>[],
  pk = ["id"],
  generated: string[] = [],
  more: object[] = [],
  query = "SELECT * FROM t",
) {
  const sent: MysqlRowEdit[][] = [];
  Object.assign(api, {
    mysqlTableKeys: async () => ({ primaryKey: pk }),
    mysqlTableDetails: async () => ({
      columns: [
        { name: "note", nullable: true, extra: "" },
        { name: "id", nullable: false, extra: "auto_increment" },
        ...generated.map((name) => ({
          name,
          nullable: true,
          extra: "STORED GENERATED",
        })),
        ...more,
      ],
    }),
    mysqlEditPreview: async (_d: string, _t: string, edits: MysqlRowEdit[]) => {
      sent.push(edits);
      return "";
    },
  });
  const result = {
    columns: sources.map((s) => s.column),
    rows: [[7, null, "0x01"]],
    sources,
  };
  const support = await mysqlEditing.prepare({
    conn: { id: "c" },
    query,
    result,
  } as never);
  return { support, sent };
}

const three = [
  source("id", "number"),
  source("note", "text"),
  source("bin", "binary"),
];

test("a result without the whole primary key is read-only", async () => {
  const { support } = await prepare([source("note", "text")]);
  assert.ok("readOnly" in support);
});

test("columns of two tables make a result read-only", async () => {
  const { support } = await prepare([
    source("id", "number"),
    source("x", "text", "u"),
  ]);
  assert.ok("readOnly" in support);
});

test("a cell edit is sent with the original row's key, and NULL stays NULL", async () => {
  const { support, sent } = await prepare(three);
  assert.ok("target" in support);
  const { target } = support;
  assert.equal(target.nullable("1"), true);
  assert.equal(target.nullable("0"), false);
  let p = setCell(NO_CHANGES, 0, "1", target.fromText(0, "1", ""));
  p = setCell(p, 0, "0", null);
  await target.preview(p);
  const [row] = sent[0];
  assert.deepEqual(row.key, [{ column: "id", kind: "number", value: 7 }]);
  // '' and NULL are different changes.
  assert.deepEqual(row.set.map((c) => [c.column, c.value]).sort(), [
    ["id", null],
    ["note", ""],
  ]);
});

test("a deleted row sends only its key; binary cells take only 0x hex", async () => {
  const { support, sent } = await prepare(three);
  assert.ok("target" in support);
  const { target } = support;
  await target.preview({
    ...NO_CHANGES,
    deleted: new Set([0]),
    cells: new Map([[0, new Map([["1", "x"]])]]),
  });
  assert.deepEqual(sent[0][0].set, []);
  assert.equal(sent[0][0].delete, true);
  assert.equal(target.fromText(0, "2", "0xAB01"), "0xAB01");
  assert.throws(() => target.fromText(0, "2", "AB01"));
  assert.throws(() => target.fromText(0, "2", "0xABC"));
});

test("a default that is an expression is no generated column, and a new row shows it", async () => {
  const column = (name: string, value: string | null, extra: string) => ({
    name,
    nullable: false,
    default: value,
    extra,
  });
  const { support } = await prepare(
    ["id", "at", "empty", "touched"].map((name) => source(name, "text")),
    ["id"],
    [],
    [
      column(
        "at",
        "CURRENT_TIMESTAMP",
        "DEFAULT_GENERATED on update CURRENT_TIMESTAMP",
      ),
      column("empty", "", ""),
      // Filled on UPDATE only: an INSERT still needs a value.
      column("touched", null, "on update CURRENT_TIMESTAMP"),
    ],
  );
  assert.ok("target" in support);
  const { insert, gridKey } = support.target;
  assert.equal(gridKey(1), "1");
  assert.deepEqual(
    [0, 1, 2, 3].map((col) => insert?.hint(col)),
    [
      t("edit.auto"),
      t("edit.default", { value: "CURRENT_TIMESTAMP" }),
      t("edit.default", { value: "''" }),
      t("edit.required"),
    ],
  );
  assert.deepEqual(insert?.required, ["3"]);
});

test("a generated column is not editable and says why when the user tries", async () => {
  const sources = [
    source("id", "number"),
    source("note", "text"),
    { ...source("x", "text"), column: null as never },
    source("total", "number"),
    source("note", "text"),
  ];
  const { support } = await prepare(sources, ["id"], ["total"]);
  assert.ok("target" in support);
  const { target } = support;
  assert.equal(target.gridKey(1), "1");
  assert.equal(target.gridKey(3), null);
  assert.equal(target.why?.(1), null);
  assert.equal(target.why?.(2), t("edit.computed"));
  assert.equal(target.why?.(3), t("edit.generated"));
  assert.equal(target.why?.(4), t("edit.twice"));
  // It still finds its row when it is the key, but is never set.
  assert.equal(target.nullable?.("3"), false);
});

test("old versions of rows are read-only: their key is the current row's", async () => {
  const query = "SELECT * FROM t FOR SYSTEM_TIME ALL";
  const { support } = await prepare(three, ["id"], [], [], query);
  assert.ok("readOnly" in support);
});
