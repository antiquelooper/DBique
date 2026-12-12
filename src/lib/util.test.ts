// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { formatBytes, formatMs, formatSeconds } from "./util.ts";

test("durations in ms: ms, one decimal under 10 s, whole seconds, then minutes", () => {
  assert.equal(formatMs(12), "12 ms");
  assert.equal(formatMs(1250), "1.3 s");
  assert.equal(formatMs(42_000), "42 s");
  assert.equal(formatMs(184_000), "3 min 4 s");
  assert.equal(formatMs(119_700), "2 min 0 s");
});

test("durations in seconds keep the two biggest units", () => {
  assert.equal(formatSeconds(5), "5s");
  assert.equal(formatSeconds(125), "2m 5s");
  assert.equal(formatSeconds(3725), "1h 2m");
  assert.equal(formatSeconds(93_784), "1d 2h 3m");
});

test("sizes: bytes whole, larger units with one decimal, a missing size as a dash", () => {
  assert.equal(formatBytes(512), "512 B");
  assert.equal(formatBytes(1536), "1.5 KB");
  assert.equal(formatBytes(null), "–");
  assert.equal(formatBytes(undefined), "–");
});
