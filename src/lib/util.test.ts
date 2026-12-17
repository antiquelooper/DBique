// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { ObjectNode } from "./types.ts";
import {
  attachName,
  formatBytes,
  formatMs,
  formatSeconds,
  starterQuery,
} from "./util.ts";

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

test("SQLite starter query: a table of an attached database names its schema", () => {
  const node = (db: string): ObjectNode => ({
    name: 'a"b',
    path: [db, 'a"b'],
    kind: "table",
    leaf: true,
    meta: null,
  });
  assert.equal(
    starterQuery("sqlite", node("main")),
    'SELECT * FROM "a""b" LIMIT 100;',
  );
  assert.equal(
    starterQuery("sqlite", node("logs")),
    'SELECT * FROM "logs"."a""b" LIMIT 100;',
  );
});

test("an attached SQLite file's schema name comes from its file name and is free", () => {
  assert.equal(attachName("C:\\data\\logs.db", []), "logs");
  assert.equal(attachName("/srv/2024 sales-q1.sqlite", []), "_2024_sales_q1");
  assert.equal(attachName("/srv/한글.db", []), "한글");
  assert.equal(attachName("/srv/.db", []), "db");
  assert.equal(attachName("/srv/Main.db", []), "Main2");
  assert.equal(attachName("/srv/logs.db", ["LOGS", "logs2"]), "logs3");
});
