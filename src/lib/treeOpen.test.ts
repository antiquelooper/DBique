import assert from "node:assert/strict";
import { test } from "node:test";
import { closeOtherDbs } from "./treeOpen.ts";

test("opening a database closes only its connection's other databases", () => {
  const open = new Set([
    "c:a",
    "o:a\0shop",
    "o:a\0shop\0orders",
    "o:a\0local",
    "o:b\0shop",
    "f:x",
  ]);
  open.add("o:a\0config");
  closeOtherDbs(open, "o:a\0config");
  assert.deepEqual(
    [...open].sort(),
    ["c:a", "f:x", "o:a\0config", "o:a\0shop\0orders", "o:b\0shop"].sort(),
  );
});

test("rows other than databases close nothing", () => {
  const keys = ["c:a", "f:x", "o:a\0shop\0orders"];
  for (const key of keys) {
    const open = new Set(["o:a\0shop", "o:a\0local", key]);
    closeOtherDbs(open, key);
    assert.equal(open.size, 3, key);
  }
});
