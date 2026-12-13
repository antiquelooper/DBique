import assert from "node:assert/strict";
import { test } from "node:test";
import { dragSlice } from "./gridDrag.ts";

test("a drag covers every index from the start to the pointer, either direction", () => {
  assert.deepEqual(dragSlice(2, 5, 10), [2, 6]);
  assert.deepEqual(dragSlice(5, 2, 10), [2, 6]);
  assert.deepEqual(dragSlice(3, 3, 10), [3, 4]);
});

test("a pointer past either end counts as the nearest column", () => {
  assert.deepEqual(dragSlice(4, -1, 10), [0, 5]);
  assert.deepEqual(dragSlice(4, 99, 10), [4, 10]);
});
