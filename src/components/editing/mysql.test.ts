// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { api } from "../../lib/api.ts";
import { NO_CHANGES, setCell } from "../../lib/editing.ts";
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
async function prepare(sources: ReturnType<typeof source>[], pk = ["id"]) {
  const sent: MysqlRowEdit[][] = [];
  Object.assign(api, {
    mysqlTableKeys: async () => ({ primaryKey: pk }),
    mysqlTableDetails: async () => ({
      columns: [
        { name: "note", nullable: true },
        { name: "id", nullable: false },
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
