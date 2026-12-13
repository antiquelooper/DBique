// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { tellApart } from "./tabNames.ts";

test("a tab with a name of its own gets nothing added", () => {
  const out = tellApart([
    { id: "a", name: "users", conn: "dev", db: "shop" },
    { id: "b", name: "orders", conn: "dev", db: "shop" },
  ]);
  assert.equal(out.size, 0);
});

test("tabs sharing a name get the database when it tells them apart", () => {
  const out = tellApart([
    { id: "a", name: "users", conn: "dev", db: "shop" },
    { id: "b", name: "users", conn: "dev", db: "shop_v2" },
    { id: "c", name: "orders", conn: "dev", db: "shop" },
  ]);
  assert.deepEqual(
    [...out],
    [
      ["a", "shop"],
      ["b", "shop_v2"],
    ],
  );
});

test("the connection, when the databases are the same", () => {
  const out = tellApart([
    { id: "a", name: "users", conn: "dev", db: "shop" },
    { id: "b", name: "users", conn: "prod", db: "shop" },
  ]);
  assert.deepEqual(
    [...out],
    [
      ["a", "dev"],
      ["b", "prod"],
    ],
  );
});

test("both, when neither alone tells them apart", () => {
  const out = tellApart([
    { id: "a", name: "users", conn: "dev", db: "shop" },
    { id: "b", name: "users", conn: "dev", db: "shop_v2" },
    { id: "c", name: "users", conn: "prod", db: "shop" },
  ]);
  assert.deepEqual(
    [...out],
    [
      ["a", "dev · shop"],
      ["b", "dev · shop_v2"],
      ["c", "prod · shop"],
    ],
  );
});

test("tabs with one name on one database keep showing it", () => {
  const out = tellApart([
    { id: "a", name: "Query 2", conn: "dev", db: "shop" },
    { id: "b", name: "Query 2", conn: "dev", db: "shop" },
  ]);
  assert.deepEqual(
    [...out],
    [
      ["a", "shop"],
      ["b", "shop"],
    ],
  );
});
