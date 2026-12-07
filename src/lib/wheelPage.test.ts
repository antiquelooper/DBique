import assert from "node:assert/strict";
import { test } from "node:test";
import { wheelTurnsPage } from "./wheelPage.ts";

/** Feeds wheel events (time, at edge) through the rule; returns the times that turned the page. */
function turns(events: [number, boolean][]): number[] {
  let lastWheel = Number.NEGATIVE_INFINITY;
  let turnedAt = Number.NEGATIVE_INFINITY;
  const out: number[] = [];
  for (const [now, atEdge] of events) {
    if (wheelTurnsPage(now, lastWheel, turnedAt, atEdge)) {
      turnedAt = now;
      out.push(now);
    }
    lastWheel = now;
  }
  return out;
}

/** A touchpad swipe: an event every 16 ms, at the edge from `edgeFrom` on. */
const swipe = (start: number, n: number, edgeFrom: number) =>
  Array.from(
    { length: n },
    (_, i) => [start + i * 16, i >= edgeFrom] as [number, boolean],
  );

test("the swipe that reaches the edge does not turn the page", () => {
  assert.deepEqual(turns(swipe(1000, 60, 10)), []);
});

test("a new gesture at the edge turns one page", () => {
  const first = swipe(1000, 30, 10);
  const second = swipe(first[29][0] + 250, 30, 0);
  assert.deepEqual(turns([...first, ...second]), [second[0][0]]);
});

test("a gesture right after a turn waits out the 0.6 s limit", () => {
  assert.deepEqual(
    turns([
      [1000, true],
      [1300, true],
      [1700, true],
    ]),
    [1000, 1700],
  );
});

test("mouse wheel notches apart from each other turn the page only at the edge", () => {
  assert.deepEqual(
    turns([
      [1000, false],
      [1400, true],
      [1800, false],
    ]),
    [1400],
  );
});
