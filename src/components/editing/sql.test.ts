// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import {
  addRow,
  changeCount,
  emptyRequired,
  hasChanges,
  NO_CHANGES,
  REVERT,
  removeAdded,
  setAdded,
  setCell,
  toggleDeleted,
} from "../../lib/editing.ts";
import { t } from "../../lib/i18n.ts";
import type { MysqlRowEdit, NewCell } from "../../lib/types.ts";
import { type SqlTable, sqlEditTarget } from "./sql.ts";

const cell = (name: string, over: Partial<NewCell> = {}): NewCell => ({
  name,
  auto: false,
  default: null,
  nullable: false,
  ...over,
});

const COLUMNS = [
  cell("id", { auto: true }),
  cell("req"),
  cell("qty", { default: "5" }),
  cell("note", { nullable: true }),
  cell("total", { nullable: true }),
];

/** The target of `SELECT <names>` over rows whose `id` is 11, 22, 33; `sent` is what it sends. */
function open(
  names: (string | null)[] = ["id", "req", "qty", "note", "total"],
  over: Partial<SqlTable> = {},
) {
  const sent: MysqlRowEdit[][] = [];
  const support = sqlEditTarget(
    {
      columns: names.map((n) => n ?? "expr"),
      rows: [11, 22, 33].map((id) => names.map((n) => (n === "id" ? id : "x"))),
      sources: names.map((column) => ({
        db: "d",
        schema: null,
        table: "t",
        alias: null,
        column,
        kind: "text",
      })),
    } as never,
    {
      name: "t",
      fold: (n) => n.toLowerCase(),
      primaryKey: ["id"],
      nullable: ["note"],
      locked: ["total"],
      columns: COLUMNS,
      preview: async (edits) => {
        sent.push(edits);
        return "";
      },
      apply: async () => ({ updated: 0, deleted: 1, inserted: 2 }),
      ...over,
    },
  );
  assert.ok("target" in support);
  const { insert } = support.target;
  assert.ok(insert);
  return { target: support.target, insert, sent };
}

test("a cell left alone says what the server will put there", () => {
  const { insert } = open();
  assert.deepEqual([0, 1, 2, 3, 4].map(insert.hint), [
    t("edit.auto"),
    t("edit.required"),
    t("edit.default", { value: "5" }),
    "NULL",
    "",
  ]);
  // The first cell to fill in is not the automatic one.
  assert.equal(insert.first, 1);
  assert.deepEqual(insert.required, ["1"]);
  assert.deepEqual(["0", "1", "2", "3", "4"].map(insert.nullable), [
    false,
    false,
    false,
    true,
    false,
  ]);
});

test("an identity that takes no value still reads automatic", () => {
  const { insert, target } = open(undefined, { locked: ["ID", "total"] });
  assert.equal(target.gridKey(0), null);
  assert.equal(insert.hint(0), t("edit.auto"));
  assert.deepEqual(insert.missing, []);
});

test("a required column the result lacks, or only computes from, blocks new rows", () => {
  assert.deepEqual(open(["id", "note", null]).insert.missing, ["req"]);
  assert.deepEqual(open(["id", "REQ"]).insert.missing, []);
});

test("without the column facts nothing is called required", () => {
  const { insert } = open(["id", "note"], { columns: undefined });
  assert.deepEqual([insert.missing, insert.required], [[], []]);
  assert.equal(insert.hint(1), "");
});

test("filling and clearing the required cells of new rows", () => {
  const { insert } = open();
  let p = addRow(addRow(NO_CHANGES));
  assert.equal(emptyRequired(p, insert), 2);
  p = setAdded(p, 0, "1", "");
  assert.equal(emptyRequired(p, insert), 1);
  p = setAdded(p, 0, "1", REVERT);
  assert.equal(emptyRequired(p, insert), 2);
  assert.equal(changeCount(p).added, 2);
  p = removeAdded(p, [0, 1]);
  assert.equal(hasChanges(p), false);
});

test("a new row goes on top and leaves the changes of existing rows on their rows", async () => {
  const { target, sent } = open();
  let p = setCell(NO_CHANGES, 1, "3", "edited");
  p = toggleDeleted(p, [2]);
  p = addRow(p);
  p = setAdded(p, 0, "3", null);
  p = setAdded(p, 0, "1", "");
  p = addRow(p);
  p = setAdded(p, 0, "1", "top");
  await target.preview(p);
  const change = (column: string, value: string | null) => ({
    column,
    kind: "text",
    value,
  });
  const key = (value: number) => [{ column: "id", kind: "text", value }];
  // Deletes, updates, inserts; each cell left alone is missing, NULL and '' are not.
  assert.deepEqual(sent[0], [
    { key: key(33), delete: true, set: [] },
    { key: key(22), delete: false, set: [change("note", "edited")] },
    { key: [], delete: false, insert: true, set: [change("req", "top")] },
    {
      key: [],
      delete: false,
      insert: true,
      set: [change("req", ""), change("note", null)],
    },
  ]);
});

test("applying says how many rows were added", async () => {
  const { target } = open();
  assert.equal(
    await target.apply(addRow(NO_CHANGES)),
    `t: ${t("edit.deletedOne")}, ${t("edit.insertedMany", { n: "2" })}`,
  );
});
