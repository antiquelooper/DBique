// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { lookup, mysqlGrid, mysqlGridMenu, singleTable } from "./mysql-grid.ts";

// SELECT e.id, e.manager_id, m.id, m.manager_id FROM employees e JOIN employees m ON …
const col = (alias: string, column: string) =>
  ({ db: "hr", table: "employees", alias, column, kind: "int" }) as const;
const sources = [
  col("e", "id"),
  col("e", "manager_id"),
  col("m", "id"),
  col("m", "manager_id"),
];
const ctx = {
  result: { sources, rows: [[1, 2, 2, 3]] },
  row: 0,
} as never;

test("a self join's right side follows its own foreign key", () => {
  const here = { ...col("m", "manager_id"), kind: "int" as const };
  const conditions = lookup(ctx, mysqlGrid, here, ["manager_id"], ["id"]);
  assert.deepEqual(conditions, [
    { column: "id", kind: "int", value: 3, negate: false },
  ]);
});

test("a self join is not one table, so it offers no UPDATE or DELETE", () => {
  assert.equal(singleTable(sources), null);
  assert.deepEqual(singleTable(sources.slice(2)), {
    db: "hr",
    table: "employees",
  });
});

// Copy › entries by label, each returning what it put on the clipboard.
function copyMenu(at: {
  row: number;
  col: number;
  rows: number[];
  cols: number[];
  range: boolean;
}) {
  const copied: string[] = [];
  const result = {
    columns: ["id", "note", "ref"],
    sources: null,
    rows: [
      [1, "", null],
      [2, "b", "x"],
      [3, "c", null],
    ],
  };
  const host = { copy: (text: string) => copied.push(text) };
  const menu = mysqlGridMenu({
    ...at,
    conn: { id: "c" },
    query: "",
    result,
    host,
  } as never);
  const first = menu[0];
  assert.ok(first !== "separator" && first.items);
  return Object.fromEntries(
    first.items.flatMap((e) =>
      e === "separator" || !e.onSelect
        ? []
        : [
            [
              e.label,
              () => {
                e.onSelect?.();
                return copied.pop();
              },
            ],
          ],
    ),
  );
}

test("a cell copies itself, its selected range and its rows, never whole columns", () => {
  const one = copyMenu({ row: 0, col: 2, rows: [0], cols: [2], range: true });
  assert.deepEqual(Object.keys(one), ["Value", "Row"]);
  assert.equal(one.Value(), "NULL");
  // NULL and an empty string stay apart.
  assert.equal(one.Row(), "1\t\tNULL");

  const range = copyMenu({
    row: 1,
    col: 1,
    rows: [2, 1],
    cols: [2, 1],
    range: true,
  });
  assert.equal(range["Selected cells"](), "b\tx\nc\tNULL");
  assert.equal(range["2 rows"](), "2\tb\tx\n3\tc\tNULL");

  // Whole rows selected: the clicked cell, not a column slice of the rows.
  const rows = copyMenu({
    row: 1,
    col: 1,
    rows: [1, 2],
    cols: [1],
    range: false,
  });
  assert.deepEqual(Object.keys(rows), ["Value", "2 rows"]);
});

test("a header copies its columns' names and every value", () => {
  const header = copyMenu({
    row: -1,
    col: 2,
    rows: [],
    cols: [2, 0],
    range: false,
  });
  assert.equal(header["Column names"](), "id, ref");
  assert.equal(header["Column values"](), "1\tNULL\n2\tx\n3\tNULL");
});
