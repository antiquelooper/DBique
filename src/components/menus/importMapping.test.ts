// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { matchColumn } from "./importMapping.ts";

test("the exact spelling wins, then the one column that differs in case", () => {
  assert.equal(matchColumn(["id", "Name"], "id"), "id");
  assert.equal(matchColumn(["id", "Name"], "NAME"), "Name");
  assert.equal(matchColumn(["id", "Name"], "missing"), undefined);
  assert.equal(matchColumn(["id"], null), undefined);
});

test("columns that differ only in case are not guessed between", () => {
  const columns = ["ID", "id"];
  assert.equal(matchColumn(columns, "ID"), "ID");
  assert.equal(matchColumn(columns, "id"), "id");
  assert.equal(matchColumn(columns, "Id"), undefined);
});
