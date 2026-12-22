// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { api } from "../../lib/api.ts";
import { NO_CHANGES, setCell } from "../../lib/editing.ts";
import { t } from "../../lib/i18n.ts";
import type { MysqlRowEdit, PgEditInfo } from "../../lib/types.ts";
import { postgresEditing } from "./postgres.ts";

interface Source {
  db: string;
  schema: string;
  table: string;
  alias: null;
  column: string;
  kind: "number" | "text" | "binary";
}

const source = (
  column: string,
  kind: Source["kind"],
  table = "t",
  schema = "s",
): Source => ({ db: "d", schema, table, alias: null, column, kind });

const info = (over: Partial<PgEditInfo> = {}): PgEditInfo => ({
  readOnly: null,
  key: ["id"],
  nullable: ["note"],
  locked: [],
  columns: [],
  ...over,
});

// Stubs the backend and records what the target sends.
async function prepare(sources: Source[], answer: PgEditInfo = info()) {
  const sent: { schema: string; table: string; edits: MysqlRowEdit[] }[] = [];
  const asked: unknown[][] = [];
  Object.assign(api, {
    postgresEditInfo: async (...args: unknown[]) => {
      asked.push(args);
      return answer;
    },
    postgresEditPreview: async (
      schema: string,
      table: string,
      edits: MysqlRowEdit[],
    ) => {
      sent.push({ schema, table, edits });
      return "";
    },
    postgresApplyEdits: async () => ({ updated: 2, deleted: 1 }),
  });
  const result = {
    columns: sources.map((s) => s.column),
    rows: [[7, null, "0x01"]],
    sources,
  };
  const support = await postgresEditing.prepare({
    conn: { id: "c" },
    query: "SELECT * FROM s.t",
    result,
  } as never);
  return { support, sent, asked };
}

const three = [
  source("id", "number"),
  source("note", "text"),
  source("bin", "binary"),
];

test("the catalog is asked about the result's own table and statement", async () => {
  const { asked } = await prepare(three);
  assert.deepEqual(asked, [["c", "d", "s", "t", "SELECT * FROM s.t"]]);
});

test("views, a missing table and joins are read-only, each with its reason", async () => {
  for (const [readOnly, key] of [
    ["view", "pgresults.view"],
    ["matview", "pgresults.matview"],
    ["foreign", "pgresults.foreign"],
    ["missing", "pgresults.missing"],
    ["query", "pgresults.notPlain"],
  ] as const) {
    const { support } = await prepare(three, info({ readOnly }));
    assert.deepEqual(support, { readOnly: t(key, { name: "s.t" }) });
  }
});

test("columns of two tables, even of one name in two schemas, are read-only", async () => {
  for (const other of [
    source("x", "text", "u"),
    source("x", "text", "t", "other"),
  ]) {
    const { support } = await prepare([source("id", "number"), other]);
    assert.deepEqual(support, { readOnly: t("edit.severalTables") });
  }
});

test("a result without the whole key, or a table without one, is read-only", async () => {
  const missing = await prepare([source("note", "text")]);
  assert.deepEqual(missing.support, {
    readOnly: t("edit.pkMissing", { columns: "id" }),
  });
  const none = await prepare(three, info({ key: [] }));
  assert.deepEqual(none.support, { readOnly: t("edit.noPk", { name: "s.t" }) });
});

test('column names are case-sensitive: "ID" is not id', async () => {
  const { support } = await prepare(three, info({ key: ["ID"] }));
  assert.deepEqual(support, {
    readOnly: t("edit.pkMissing", { columns: "ID" }),
  });
  const upper = await prepare(
    [source("ID", "number"), source("id", "text")],
    info({ key: ["ID"], nullable: ["id"] }),
  );
  assert.ok("target" in upper.support);
  // Both are editable: they are two columns.
  assert.equal(upper.support.target.gridKey(0), "0");
  assert.equal(upper.support.target.gridKey(1), "1");
  assert.equal(upper.support.target.nullable?.("1"), true);
  assert.equal(upper.support.target.nullable?.("0"), false);
});

test("a cell edit is sent with the original row's key, and NULL stays NULL", async () => {
  const { support, sent } = await prepare(three);
  assert.ok("target" in support);
  const { target } = support;
  assert.equal(target.nullable?.("1"), true);
  assert.equal(target.nullable?.("0"), false);
  let p = setCell(NO_CHANGES, 0, "1", target.fromText(0, "1", ""));
  p = setCell(p, 0, "0", null);
  await target.preview(p);
  const [row] = sent[0].edits;
  assert.deepEqual([sent[0].schema, sent[0].table], ["s", "t"]);
  assert.deepEqual(row.key, [{ column: "id", kind: "number", value: 7 }]);
  // '' and NULL are different changes.
  assert.deepEqual(row.set.map((c) => [c.column, c.value]).sort(), [
    ["id", null],
    ["note", ""],
  ]);
});

test("generated columns cannot be edited, but still find their row", async () => {
  const { support, sent } = await prepare(three, info({ locked: ["id"] }));
  assert.ok("target" in support);
  const { target } = support;
  assert.equal(target.gridKey(0), null);
  assert.equal(target.gridKey(1), "1");
  await target.preview({ ...NO_CHANGES, deleted: new Set([0]) });
  assert.deepEqual(sent[0].edits[0].key, [
    { column: "id", kind: "number", value: 7 },
  ]);
});

test("a deleted row sends only its key; bytea cells take only 0x hex", async () => {
  const { support, sent } = await prepare(three);
  assert.ok("target" in support);
  const { target } = support;
  await target.preview({
    ...NO_CHANGES,
    deleted: new Set([0]),
    cells: new Map([[0, new Map([["1", "x"]])]]),
  });
  assert.deepEqual(sent[0].edits[0].set, []);
  assert.equal(sent[0].edits[0].delete, true);
  assert.equal(target.fromText(0, "2", "0xAB01"), "0xAB01");
  assert.throws(() => target.fromText(0, "2", "AB01"));
  assert.throws(() => target.fromText(0, "2", "0xABC"));
});

test("applying names the table and what changed", async () => {
  const { support } = await prepare(three);
  assert.ok("target" in support);
  const notice = await support.target.apply({
    ...NO_CHANGES,
    cells: new Map([[0, new Map([["1", "x"]])]]),
  });
  assert.equal(
    notice,
    `s.t: ${t("edit.updatedMany", { n: "2" })}, ${t("edit.deletedOne")}`,
  );
});

test("columns that cannot be edited say why: computed, generated or identity always, repeated", async () => {
  const sources = [
    source("id", "number"),
    source("name", "text"),
    { ...source("x", "number"), column: null as never },
    source("total", "number"),
    source("name", "text"),
  ];
  const { support } = await prepare(sources, info({ locked: ["id", "total"] }));
  assert.ok("target" in support);
  const { target } = support;
  assert.deepEqual(
    sources.map((_, i) => target.why?.(i)),
    [
      t("edit.generated"),
      null,
      t("edit.computed"),
      t("edit.generated"),
      t("edit.twice"),
    ],
  );
  assert.deepEqual(
    sources.map((_, i) => target.gridKey(i)),
    [null, "1", null, null, null],
  );
});
