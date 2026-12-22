// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { api } from "../../lib/api.ts";
import { NO_CHANGES, setCell } from "../../lib/editing.ts";
import { t } from "../../lib/i18n.ts";
import type { MysqlRowEdit, SqliteEditInfo } from "../../lib/types.ts";
import { sqliteEditing } from "./sqlite.ts";

interface Source {
  db: string;
  schema: null;
  table: string;
  alias: null;
  column: string;
  kind: "number" | "text" | "binary";
}

const source = (
  column: string,
  kind: Source["kind"],
  table = "t",
  db = "main",
): Source => ({ db, schema: null, table, alias: null, column, kind });

const info = (over: Partial<SqliteEditInfo> = {}): SqliteEditInfo => ({
  readOnly: null,
  key: ["id"],
  rowid: false,
  nullable: ["note"],
  locked: [],
  columns: [],
  ...over,
});

// Stubs the backend and records what the target sends.
async function prepare(sources: Source[], answer: SqliteEditInfo = info()) {
  const sent: { table: string; edits: MysqlRowEdit[] }[] = [];
  const asked: unknown[][] = [];
  Object.assign(api, {
    sqliteEditInfo: async (...args: unknown[]) => {
      asked.push(args);
      return answer;
    },
    sqliteEditPreview: async (table: string, edits: MysqlRowEdit[]) => {
      sent.push({ table, edits });
      return "";
    },
    sqliteApplyEdits: async () => ({ updated: 1, deleted: 2 }),
  });
  const result = {
    columns: sources.map((s) => s.column),
    rows: [[7, null, "0x01"]],
    sources,
  };
  const support = await sqliteEditing.prepare({
    conn: { id: "c" },
    query: "SELECT * FROM t",
    result,
  } as never);
  return { support, sent, asked };
}

const three = [
  source("id", "number"),
  source("note", "text"),
  source("pic", "binary"),
];

test("the schema is asked about the result's own table and statement", async () => {
  const { asked } = await prepare(three);
  assert.deepEqual(asked, [["c", "t", "SELECT * FROM t"]]);
});

test("a join, a view and a table outside the file are read-only, each with its reason", async () => {
  for (const [readOnly, key] of [
    ["query", "sqliteresults.notPlain"],
    ["view", "sqliteresults.view"],
    ["missing", "sqliteresults.missing"],
  ] as const) {
    const { support } = await prepare(three, info({ readOnly }));
    assert.deepEqual(support, { readOnly: t(key) });
  }
});

test("columns of two tables, or of a temporary table of the same name, are read-only", async () => {
  for (const other of [
    source("x", "text", "u"),
    source("x", "text", "t", "temp"),
  ]) {
    const { support, asked } = await prepare([source("id", "number"), other]);
    assert.deepEqual(support, { readOnly: t("edit.severalTables") });
    assert.deepEqual(asked, []);
  }
});

test("a table without a primary key needs rowid in the result", async () => {
  const rowid = info({ key: ["rowid"], rowid: true });
  const without = await prepare(three, rowid);
  assert.deepEqual(without.support, {
    readOnly: t("sqliteresults.noRowid", { name: "t" }),
  });

  // `SELECT rowid, * FROM t`: SQLite names the column rowid whichever alias selected it.
  const { support, sent } = await prepare(
    [source("rowid", "number"), source("note", "text")],
    rowid,
  );
  assert.ok("target" in support);
  await support.target.preview(
    setCell(NO_CHANGES, 0, "1", support.target.fromText(0, "1", "x")),
  );
  assert.deepEqual(sent, [
    {
      table: "t",
      edits: [
        {
          key: [{ column: "rowid", kind: "number", value: 7 }],
          delete: false,
          set: [{ column: "note", kind: "text", value: "x" }],
        },
      ],
    },
  ]);
});

test("a result without the whole primary key is read-only", async () => {
  const { support } = await prepare([source("note", "text")]);
  assert.deepEqual(support, {
    readOnly: t("edit.pkMissing", { columns: "id" }),
  });
});

test("names ignore ASCII case, as SQLite's do", async () => {
  const { support, sent } = await prepare(
    three,
    info({ key: ["ID"], nullable: ["NOTE"] }),
  );
  assert.ok("target" in support);
  const { target } = support;
  assert.equal(target.nullable?.("1"), true);
  await target.preview({ ...NO_CHANGES, deleted: new Set([0]) });
  assert.deepEqual(sent[0].edits[0], {
    key: [{ column: "id", kind: "number", value: 7 }],
    delete: true,
    set: [],
  });
  // Beyond ASCII SQLite folds no case: "É" is not "é".
  const accented = await prepare([source("é", "number")], info({ key: ["É"] }));
  assert.deepEqual(accented.support, {
    readOnly: t("edit.pkMissing", { columns: "É" }),
  });
});

test("generated columns cannot be edited; BLOB cells take only 0x hex", async () => {
  const { support } = await prepare(three, info({ locked: ["note"] }));
  assert.ok("target" in support);
  const { target } = support;
  assert.equal(target.gridKey(1), null);
  assert.equal(target.why?.(1), t("edit.generated"));
  assert.equal(target.fromText(0, "2", "0xAB01"), "0xAB01");
  assert.throws(() => target.fromText(0, "2", "AB01"));
  assert.throws(() => target.fromText(0, "2", "0xABC"));
  // Text of other columns goes as typed; the backend stores it by the column's affinity.
  assert.equal(target.fromText(0, "0", "12"), "12");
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
    `t: ${t("edit.updatedOne")}, ${t("edit.deletedMany", { n: "2" })}`,
  );
});
