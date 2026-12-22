// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import {
  CompactSelection,
  type GridSelection,
} from "@glideapps/glide-data-grid";
import { gridRow, moveSelection, resultRow, splitRows } from "./gridRows.ts";

const NONE: GridSelection = {
  rows: CompactSelection.empty(),
  columns: CompactSelection.empty(),
};
const cells = (y: number, height = 1): GridSelection => ({
  ...NONE,
  current: {
    cell: [2, y],
    range: { x: 1, y, width: 3, height },
    rangeStack: [],
  },
});

test("a grid row is a new row or exactly the result row it shows", () => {
  for (const added of [0, 1, 3]) {
    for (let at = 0; at < added; at++) assert.equal(resultRow(at, added), null);
    for (let row = 0; row < 5; row++)
      assert.equal(resultRow(gridRow(row, added), added), row);
  }
});

test("selected rows split into new rows and result rows, none lost or mixed up", () => {
  assert.deepEqual(splitRows([0, 1, 2, 5], 2), { fresh: [0, 1], rows: [0, 3] });
  assert.deepEqual(splitRows([4, 0], 0), { fresh: [], rows: [4, 0] });
});

test("a selection stays on its result rows when new rows come and go", () => {
  // Result rows 1-2 selected as cells, and 1 and 3 as whole rows.
  const range = cells(1, 2);
  const rows = {
    ...NONE,
    rows: CompactSelection.fromSingleSelection(1).add(3),
  };
  for (const [from, to] of [
    [0, 2],
    [3, 1],
    [2, 0],
  ]) {
    const moved = moveSelection(
      moveSelection(range, 0, from, NONE),
      from,
      to,
      NONE,
    );
    assert.deepEqual(moved.current?.cell, [2, gridRow(1, to)]);
    assert.deepEqual(moved.current?.range, {
      x: 1,
      y: gridRow(1, to),
      width: 3,
      height: 2,
    });
    const picked = moveSelection(
      moveSelection(rows, 0, from, NONE),
      from,
      to,
      NONE,
    ).rows.toArray();
    assert.deepEqual(splitRows(picked, to), { fresh: [], rows: [1, 3] });
  }
});

test("removing a selected new row selects nothing, not the row that takes its place", () => {
  assert.equal(moveSelection(cells(0), 1, 0, NONE), NONE);
  assert.equal(moveSelection(cells(1, 4), 2, 1, NONE), NONE);
  const rows = { ...NONE, rows: CompactSelection.fromSingleSelection([1, 4]) };
  assert.equal(moveSelection(rows, 2, 0, NONE), NONE);
});
