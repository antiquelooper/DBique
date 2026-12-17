// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { parseChannels } from "./pgChannels.ts";

test("a plain list is split on commas and trimmed, empties dropped", () => {
  assert.deepEqual(parseChannels("orders, alerts"), ["orders", "alerts"]);
  assert.deepEqual(parseChannels(" a ,, b , "), ["a", "b"]);
  assert.deepEqual(parseChannels(""), []);
  assert.deepEqual(parseChannels(' , "" ,'), []);
});

test("a quoted name keeps its commas, spaces, and doubled quotes", () => {
  assert.deepEqual(parseChannels('"a,b", c'), ["a,b", "c"]);
  assert.deepEqual(parseChannels(' " x " '), [" x "]);
  assert.deepEqual(parseChannels('"say ""hi"""'), ['say "hi"']);
});

test("an unterminated quote takes the rest as the name", () => {
  assert.deepEqual(parseChannels('a, "b, c'), ["a", "b, c"]);
});

test("a quote inside an unquoted name is part of it", () => {
  assert.deepEqual(parseChannels('a"b, c'), ['a"b', "c"]);
});
