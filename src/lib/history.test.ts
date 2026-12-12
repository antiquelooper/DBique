// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import {
  databasesOf,
  filterEntries,
  formatDuration,
  groupByDay,
  historyEntries,
  oneLine,
  persistable,
  recordsHistory,
} from "./history.ts";
import type { HistoryEntry, ScriptResult, StatementOutcome } from "./types.ts";

const entry = (over: Partial<HistoryEntry> = {}): HistoryEntry => ({
  at: 0,
  db: "shop",
  statement: "SELECT 1",
  durationMs: 1,
  ok: true,
  error: null,
  rows: null,
  affected: null,
  ...over,
});

const outcome = (over: Partial<StatementOutcome> = {}): StatementOutcome => ({
  status: "ok",
  elapsedMs: 10,
  result: null,
  rows: 0,
  dropped: false,
  error: null,
  ...over,
});

const result = (columns: string[], affected: number | null = null) => ({
  columns,
  rows: [],
  affected,
  truncated: false,
  elapsedMs: 0,
  documents: null,
  sources: null,
  paging: null,
});

test("every statement that ran becomes an entry; skipped ones have none", () => {
  const res: ScriptResult = {
    outcomes: [
      outcome({ elapsedMs: 5, result: result(["id"]), rows: 7 }),
      outcome({ elapsedMs: 3, result: result([], 2) }),
      outcome({
        status: "error",
        elapsedMs: 4,
        error: { kind: "query", message: "Unknown column 'x'\nsecond line" },
      }),
    ],
    cancelled: false,
  };
  const entries = historyEntries(
    ["  SELECT id FROM a ", "UPDATE a SET b = 1", "SELECT x", "SELECT skipped"],
    res,
    1000,
    ["shop", "shop", "shop", "shop"],
  );
  assert.equal(entries.length, 3);
  assert.deepEqual(entries[0], {
    at: 1000,
    db: "shop",
    statement: "SELECT id FROM a",
    durationMs: 5,
    ok: true,
    error: null,
    rows: 7,
    affected: null,
  });
  // The rows of a statement that returns none are not rows; affected rows are.
  assert.equal(entries[1].rows, null);
  assert.equal(entries[1].affected, 2);
  // Statements ran one after another.
  assert.deepEqual(
    entries.map((e) => e.at),
    [1000, 1005, 1008],
  );
  assert.equal(entries[2].ok, false);
  assert.equal(entries[2].error, "Unknown column 'x'");
});

test("a stopped statement is recorded as cancelled", () => {
  const res: ScriptResult = {
    outcomes: [outcome({ status: "cancelled" })],
    cancelled: true,
  };
  const [e] = historyEntries(["SELECT SLEEP(9)"], res, 0, [null]);
  assert.equal(e.ok, false);
  assert.equal(e.error, null);
  assert.equal(e.db, null);
});

test("saved tabs drop text that sets or sends a password", () => {
  assert.equal(persistable("ALTER USER a IDENTIFIED  BY 'x'", "mysql"), "");
  assert.equal(persistable("db.createUser({user:'a',pwd:'x'})", "mongodb"), "");
  assert.equal(persistable("SELECT 1;\nSET PASSWORD = 'x'", "mysql"), "");
  assert.equal(
    persistable("CREATE ROLE a LOGIN ENCRYPTED PASSWORD 'x'", "postgres"),
    "",
  );
  assert.equal(
    persistable("SELECT * FROM t WHERE kind = 'password'", "postgres"),
    "SELECT * FROM t WHERE kind = 'password'",
  );
  for (const secret of [
    "ALTER USER u IDENTIFIED\nBY 'x'",
    "CHANGE MASTER TO MASTER_PASSWORD='x'",
    "START REPLICA USER='r' PASSWORD='x'",
    "SELECT * FROM users WHERE password = 'x'",
    "SELECT PASSWORD ('x')",
    "SET\n PASSWORD FOR a = 'x'",
  ])
    assert.equal(persistable(secret, "mysql"), "", secret);
  assert.equal(persistable("GET a\n  AUTH secret", "redis"), "");
  assert.equal(
    persistable("SELECT password FROM users", "mysql"),
    "SELECT password FROM users",
  );
  assert.equal(persistable("GET auth:token", "redis"), "GET auth:token");
});

test("each statement is recorded in the database it ran in", () => {
  const res: ScriptResult = {
    outcomes: [outcome(), outcome()],
    cancelled: false,
  };
  const entries = historyEntries(["USE shop", "DELETE FROM orders"], res, 0, [
    "test",
    "shop",
    "shop",
  ]);
  assert.deepEqual(
    entries.map((e) => e.db),
    ["test", "shop"],
  );
});

test("search matches any part of a statement in any case, and the database filter narrows", () => {
  const entries = [
    entry({ statement: "SELECT * FROM Users", db: "shop" }),
    entry({ statement: "DELETE FROM orders", db: "shop" }),
    entry({ statement: "select name from users", db: "blog" }),
    entry({ statement: "SHOW TABLES", db: null }),
  ];
  assert.equal(filterEntries(entries, "", null).length, 4);
  assert.deepEqual(
    filterEntries(entries, " USERS ", null).map((e) => e.db),
    ["shop", "blog"],
  );
  assert.deepEqual(
    filterEntries(entries, "users", "blog").map((e) => e.statement),
    ["select name from users"],
  );
  assert.equal(filterEntries(entries, "", "shop").length, 2);
  assert.deepEqual(databasesOf(entries), ["blog", "shop"]);
});

test("entries are grouped by local day: today, yesterday, then dates", () => {
  const at = (day: number, hour: number) =>
    new Date(2026, 11, day, hour, 30).getTime();
  const now = at(4, 15);
  const groups = groupByDay(
    [
      entry({ at: at(4, 14), statement: "a" }),
      entry({ at: at(4, 1), statement: "b" }),
      entry({ at: at(3, 23), statement: "c" }),
      entry({ at: at(1, 12), statement: "d" }),
      entry({ at: at(1, 8), statement: "e" }),
      entry({ at: new Date(2025, 11, 31, 9).getTime(), statement: "f" }),
    ],
    now,
  );
  assert.deepEqual(
    groups.map((g) => [g.day, g.items.map((e) => e.statement).join("")]),
    [
      [0, "ab"],
      [1, "c"],
      ["2026-12-01", "de"],
      ["2025-12-31", "f"],
    ],
  );
  // A new month and a new year: "yesterday" is a calendar day, not 24 hours.
  const jan = new Date(2026, 0, 1, 0, 10).getTime();
  const days = groupByDay(
    [
      entry({ at: jan }),
      entry({ at: new Date(2025, 11, 31, 23, 50).getTime() }),
    ],
    jan + 1000,
  ).map((g) => g.day);
  assert.deepEqual(days, [0, 1]);
});

test("statements show on one line, and durations read naturally", () => {
  assert.equal(
    oneLine("SELECT *\n  FROM\ta  WHERE 1 "),
    "SELECT * FROM a WHERE 1",
  );
  assert.equal(formatDuration(12), "12 ms");
  assert.equal(formatDuration(1250), "1.3 s");
  assert.equal(formatDuration(42_000), "42 s");
  assert.equal(formatDuration(184_000), "3 min 4 s");
});

test("history is on by default, never for Production, and the choice wins elsewhere", () => {
  assert.equal(recordsHistory(null, false), true);
  assert.equal(recordsHistory(null, true), false);
  assert.equal(recordsHistory(true, true), false);
  assert.equal(recordsHistory(false, false), false);
});
