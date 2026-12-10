import assert from "node:assert/strict";
import { test } from "node:test";
import { filterTree, listKey, matcher } from "./treeFilter.ts";
import type { ObjectNode, Tree } from "./types.ts";

// Folder Work > Team; connection "Shop DB" in Team with databases app (loaded: users, orders)
// and logs (never expanded); connection "cache" at the root with no loaded databases.
const tree = {
  folders: [
    { id: "w", name: "Work", parentId: null },
    { id: "t", name: "Team", parentId: "w" },
  ],
  connections: [
    { id: "s", name: "Shop DB", folderId: "t" },
    { id: "r", name: "cache", folderId: null },
  ],
} as unknown as Tree;

const node = (path: string[]): ObjectNode => ({
  name: path[path.length - 1],
  path,
  kind: path.length === 1 ? "database" : "table",
  leaf: path.length > 1,
  meta: null,
});

const lists = new Map([
  [listKey("s", []), [node(["app"]), node(["logs"])]],
  [listKey("s", ["app"]), [node(["app", "users"]), node(["app", "orders"])]],
]);

const run = (text: string) => {
  const re = matcher(text);
  assert.ok(re);
  const f = filterTree(tree, lists, re);
  return { shown: [...f.shown].sort(), through: [...f.through].sort() };
};

test("a table shows with every row above it, and those rows open", () => {
  const rows = ["c:s", "f:t", "f:w", "o:s\0app"];
  assert.deepEqual(run("USER"), {
    shown: [...rows, "o:s\0app\0users"].sort(),
    through: rows.sort(),
  });
});

test("a matching row above nothing that matches shows closed", () => {
  assert.deepEqual(run("team"), { shown: ["f:t", "f:w"], through: ["f:w"] });
  assert.deepEqual(run("log"), {
    shown: ["c:s", "f:t", "f:w", "o:s\0logs"],
    through: ["c:s", "f:t", "f:w"],
  });
  assert.deepEqual(run("cach"), { shown: ["c:r"], through: [] });
});

test("nothing matches; lists not loaded are not searched", () => {
  assert.deepEqual(run("zzz"), { shown: [], through: [] });
});

test("the text is literal, and split puts the hits at odd indexes", () => {
  assert.equal(matcher("  "), null);
  const re = matcher("a.(b");
  assert.ok(re);
  assert.equal("xa.(bx".search(re), 1);
  assert.equal("xaxxbx".search(re), -1);
  assert.deepEqual("Shop DB shop".split(matcher("SHOP") ?? ""), [
    "",
    "Shop",
    " DB ",
    "shop",
    "",
  ]);
});

test("PostgreSQL: a table opens its schema and its database", () => {
  const pg = new Map([
    [listKey("s", []), [node(["shop"])]],
    [listKey("s", ["shop"]), [{ ...node(["shop", "sales"]), leaf: false }]],
    [listKey("s", ["shop", "sales"]), [node(["shop", "sales", "orders"])]],
  ]);
  const re = matcher("order");
  assert.ok(re);
  const f = filterTree(tree, pg, re);
  const rows = ["c:s", "f:t", "f:w", "o:s\0shop", "o:s\0shop\0sales"];
  assert.deepEqual([...f.through].sort(), rows.sort());
  assert.deepEqual(
    [...f.shown].sort(),
    [...rows, "o:s\0shop\0sales\0orders"].sort(),
  );
});
