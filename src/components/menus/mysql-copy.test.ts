// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { toJson, uniqueNames } from "./mysql-copy.ts";

test("repeated column names get suffixes and never collide with a real column", () => {
  assert.deepEqual(uniqueNames(["id", "name", "id"]), ["id", "name", "id_2"]);
  assert.deepEqual(uniqueNames(["id", "id", "id_2"]), ["id", "id_3", "id_2"]);
});

test("Copy as JSON keeps both values of a joined id", () => {
  const rows = JSON.parse(toJson(["id", "id"], [[1, 2]]));
  assert.deepEqual(rows, [{ id: 1, id_2: 2 }]);
});
