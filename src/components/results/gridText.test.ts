// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { findCells, perCell, storedText } from "./gridText.ts";

const rows: unknown[][] = [
  [1, "Alpha", { tags: ["Red"], n: 2 }],
  [null, undefined, "beta"],
];
const ncols = 3;

test("stored cells read as the grid shows them", () => {
  assert.deepEqual(
    rows.map((r) => r.map(storedText)),
    [
      ["1", "Alpha", '{"tags":["Red"],"n":2}'],
      ["NULL", "", "beta"],
    ],
  );
});

test("a cell's text is worked out once and kept", () => {
  let calls = 0;
  const lower = perCell(ncols, (col, row) => {
    calls++;
    return storedText(rows[row][col]).toLowerCase();
  });
  const none = new Map<number, string>();
  findCells(rows.length, ncols, lower, none, "a");
  findCells(rows.length, ncols, lower, none, "al");
  assert.equal(calls, rows.length * ncols);
});

test("Find matches JSON, NULL and text cells, ignoring case", () => {
  const lower = perCell(ncols, (col, row) =>
    storedText(rows[row][col]).toLowerCase(),
  );
  const none = new Map<number, string>();
  assert.deepEqual(findCells(2, ncols, lower, none, '"red"'), [2]);
  assert.deepEqual(findCells(2, ncols, lower, none, "null"), [3]);
  assert.deepEqual(findCells(2, ncols, lower, none, "a"), [1, 2, 5]);
  assert.deepEqual(findCells(2, ncols, lower, none, ""), []);
});

test("a changed cell is found by its new text, not the stored one", () => {
  const lower = perCell(ncols, (col, row) =>
    storedText(rows[row][col]).toLowerCase(),
  );
  // Row 1's text cell (flat 5) is edited from "beta" to "Gamma"; the NULL one (flat 3) to "Beta".
  const edited = new Map([
    [5, "gamma"],
    [3, "beta"],
  ]);
  assert.deepEqual(findCells(2, ncols, lower, edited, "beta"), [3]);
  assert.deepEqual(findCells(2, ncols, lower, edited, "gamma"), [5]);
});
