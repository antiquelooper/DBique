// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { lookup, singleTable } from "./mysql-grid.ts";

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
  const conditions = lookup(ctx, here, ["manager_id"], ["id"]);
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
