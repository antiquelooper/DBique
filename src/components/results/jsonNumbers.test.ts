// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { keepsNumbers } from "./jsonNumbers.ts";

const pretty = (text: string) => JSON.stringify(JSON.parse(text), null, 2);

test("a pretty-print that changes a number is detected", () => {
  for (const text of [
    '{"id": 9007199254740993}',
    '{"price": 10.50}',
    "[1.0, 2]",
    '{"n": 1e2}',
  ]) {
    assert.equal(keepsNumbers(text, pretty(text)), false, text);
  }
});

test("plain JSON keeps its numbers, and digits in strings are not numbers", () => {
  for (const text of [
    '{"a": 1, "b": [2.5, -3.5], "s": "x 1.0 \\" 9007199254740993"}',
    '{"é": "\\u00e9"}',
    "[]",
  ]) {
    assert.equal(keepsNumbers(text, pretty(text)), true, text);
  }
});
