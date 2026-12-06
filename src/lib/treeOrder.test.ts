import assert from "node:assert/strict";
import { test } from "node:test";
import { placeFor, type TreeMove } from "./treeOrder.ts";
import type { Tree } from "./types.ts";

// Root: folders a, b and connections x, y. Inside a: folder c and connection z.
const tree = {
  folders: [
    { id: "a", name: "a", parentId: null },
    { id: "b", name: "b", parentId: null },
    { id: "c", name: "c", parentId: "a" },
  ],
  connections: [
    { id: "x", folderId: null },
    { id: "y", folderId: null },
    { id: "z", folderId: "a" },
  ],
} as unknown as Tree;

const conn = (id: string, parentId: string | null): TreeMove => ({
  kind: "conn",
  id,
  parentId,
});
const folder = (id: string, parentId: string | null): TreeMove => ({
  kind: "folder",
  id,
  parentId,
});

test("the upper half of a sibling puts the item before it, the lower half after it", () => {
  assert.deepEqual(
    placeFor(tree, conn("y", null), { kind: "conn", id: "x", frac: 0.2 }),
    { parentId: null, before: "x", mark: { id: "x", edge: "before" } },
  );
  assert.deepEqual(
    placeFor(tree, conn("x", null), { kind: "conn", id: "y", frac: 0.8 }),
    { parentId: null, before: null, mark: { id: "y", edge: "after" } },
  );
  // Into another folder's list, after its last connection.
  assert.deepEqual(
    placeFor(tree, conn("x", null), { kind: "conn", id: "z", frac: 0.9 }),
    { parentId: "a", before: null, mark: { id: "z", edge: "after" } },
  );
});

test("a drop that leaves the item where it is does nothing", () => {
  assert.equal(
    placeFor(tree, conn("x", null), { kind: "conn", id: "y", frac: 0.2 }),
    undefined,
  );
  assert.equal(
    placeFor(tree, conn("x", null), { kind: "conn", id: "x", frac: 0.5 }),
    undefined,
  );
  assert.equal(placeFor(tree, conn("x", null), { parentId: null }), undefined);
});

test("a connection over a folder row goes into it; a folder only over the row's middle", () => {
  assert.deepEqual(
    placeFor(tree, conn("x", null), { kind: "folder", id: "b", frac: 0.1 }),
    { parentId: "b", before: null, mark: { id: "b", edge: "into" } },
  );
  assert.deepEqual(
    placeFor(tree, folder("b", null), { kind: "folder", id: "a", frac: 0.1 }),
    { parentId: null, before: "a", mark: { id: "a", edge: "before" } },
  );
  assert.deepEqual(
    placeFor(tree, folder("b", null), { kind: "folder", id: "a", frac: 0.5 }),
    { parentId: "a", before: null, mark: { id: "a", edge: "into" } },
  );
  // A folder over a connection goes into the connection's folder: c to the root.
  assert.deepEqual(
    placeFor(tree, folder("c", "a"), { kind: "conn", id: "x", frac: 0.5 }),
    { parentId: null, before: null, mark: null },
  );
});

test("a folder cannot go into itself or below it", () => {
  assert.equal(
    placeFor(tree, folder("a", null), { kind: "folder", id: "c", frac: 0.5 }),
    undefined,
  );
  assert.equal(
    placeFor(tree, folder("a", null), { kind: "folder", id: "c", frac: 0.1 }),
    undefined,
  );
  assert.equal(placeFor(tree, folder("a", null), { parentId: "a" }), undefined);
});
