import assert from "node:assert/strict";
import { test } from "node:test";
import { renderedRows, visibleRows } from "./treeWindow";

test("every row in the viewport is rendered, with two pages to spare", () => {
  // A fractional row height, as a font size other than 13 gives.
  const h = 29.0625;
  const view = 700;
  const count = 5000;
  for (let above = 0; above <= count * h - view; above += 997.3) {
    const { from, to } = visibleRows(above, view, h, count);
    assert.ok(from * h <= Math.max(0, above - 2 * view), `above at ${above}`);
    assert.ok(
      to * h >= Math.min(count * h, above + 3 * view),
      `below at ${above}`,
    );
    assert.ok(to - from <= 7 * Math.ceil(view / h), `rows at ${above}`);
  }
});

test("a list off the viewport renders no range", () => {
  const below = visibleRows(-5000, 700, 27, 1000);
  assert.equal(below.to - below.from, 0);
  const past = visibleRows(1000 * 27 + 5000, 700, 27, 1000);
  assert.equal(past.to - past.from, 0);
});

test("pinned rows join the range once, in order; those out of the list are left out", () => {
  assert.deepEqual(
    renderedRows({ from: 3, to: 6 }, [0, 9, 4, -1, 10], 10),
    [0, 3, 4, 5, 9],
  );
  // The list got shorter than the range since it was measured.
  assert.deepEqual(renderedRows({ from: 3, to: 6 }, [], 4), [3]);
});
