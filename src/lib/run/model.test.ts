import assert from "node:assert/strict";
import { test } from "node:test";
import type { QueryResult, StatementOutcome } from "../types.ts";
import { buildRun, LOG, sessionOver, withPage } from "./model.ts";

const result = (over: Partial<QueryResult> = {}): QueryResult => ({
  columns: ["a"],
  rows: [[1]],
  affected: null,
  truncated: false,
  elapsedMs: 3,
  documents: null,
  sources: null,
  paging: null,
  ...over,
});

const ok = (over: Partial<StatementOutcome> = {}): StatementOutcome => ({
  status: "ok",
  elapsedMs: 3,
  result: result(),
  rows: 1,
  dropped: false,
  error: null,
  ...over,
});

const failed: StatementOutcome = {
  status: "error",
  elapsedMs: 1,
  result: null,
  rows: 0,
  dropped: false,
  error: { kind: "query", message: "boom" },
};

test("a single statement keeps its result, even without rows", () => {
  const write = result({ columns: [], rows: [], affected: 2 });
  const run = buildRun(["UPDATE t SET a = 1"], {
    outcomes: [ok({ result: write, rows: 0 })],
    cancelled: false,
  });
  assert.equal(run.multi, false);
  assert.equal(run.sets.length, 1);
  assert.equal(run.shown, 0);
  assert.equal(run.log[0].affected, 2);
  assert.equal(run.log[0].rows, null);
});

test("a single failed statement is the run's error", () => {
  const run = buildRun(["SELECT x"], { outcomes: [failed], cancelled: false });
  assert.deepEqual(run.error, { kind: "query", message: "boom" });
  assert.equal(run.sets.length, 0);
});

test("a script keeps only row-returning results and opens on the first", () => {
  const write = result({ columns: [], rows: [], affected: 1 });
  const run = buildRun(["SELECT 1", "INSERT x", "SELECT 2"], {
    outcomes: [ok(), ok({ result: write, rows: 0 }), ok()],
    cancelled: false,
  });
  assert.equal(run.multi, true);
  assert.deepEqual(
    run.sets.map((s) => s.sql),
    ["SELECT 1", "SELECT 2"],
  );
  assert.deepEqual(
    run.log.map((e) => e.set),
    [0, undefined, 1],
  );
  assert.equal(run.shown, 0);
  assert.equal(run.error, undefined);
});

test("a script that stopped on an error opens on its log and lists what was skipped", () => {
  const run = buildRun(["SELECT 1", "SELECT x", "SELECT 3"], {
    outcomes: [ok(), failed],
    cancelled: false,
  });
  assert.equal(run.shown, LOG);
  assert.deepEqual(
    run.log.map((e) => e.status),
    ["ok", "error", "skipped"],
  );
  assert.equal(run.sets.length, 1);
});

test("results past the cap appear in the log only", () => {
  const run = buildRun(["SELECT 1", "SELECT 2"], {
    outcomes: [
      ok(),
      ok({ dropped: true, result: result({ rows: [] }), rows: 40 }),
    ],
    cancelled: false,
  });
  assert.equal(run.sets.length, 1);
  assert.equal(run.log[1].rows, 40);
  assert.equal(run.log[1].set, undefined);
});

test("stopping marks the run and skips the rest", () => {
  const stopped: StatementOutcome = {
    ...failed,
    status: "cancelled",
    error: null,
  };
  const run = buildRun(["SELECT SLEEP(9)", "SELECT 2"], {
    outcomes: [stopped],
    cancelled: true,
  });
  assert.equal(run.cancelled, true);
  assert.equal(run.shown, LOG);
  assert.deepEqual(
    run.log.map((e) => e.status),
    ["cancelled", "skipped"],
  );
});

test("a new page replaces the result and keeps a counted total", () => {
  const paging = { page: 0, pageSize: 2, hasMore: true, total: null };
  const run = buildRun(["SELECT a FROM t", "SELECT 2"], {
    outcomes: [ok({ result: result({ paging }) }), ok()],
    cancelled: false,
  });
  const counted = {
    ...run,
    sets: run.sets.map((s, i) => (i === 0 ? { ...s, total: 5 } : s)),
  };
  const next = withPage(counted, 0, result({ paging: { ...paging, page: 1 } }));
  assert.equal(next.sets[0].result.paging?.page, 1);
  assert.equal(next.sets[0].total, 5);
  // The last page knows the total itself.
  const last = withPage(
    next,
    0,
    result({ paging: { ...paging, page: 2, hasMore: false, total: 5 } }),
  );
  assert.equal(last.sets[0].total, 5);
  assert.equal(next.sets[1], counted.sets[1]);
});

test("a count that gave up rises with the documents seen", () => {
  const docs = (n: number) => Array.from({ length: n }, (_, i) => ({ i }));
  const first = result({
    documents: docs(50),
    paging: {
      page: 0,
      pageSize: 50,
      hasMore: true,
      total: 50,
      totalKind: "atLeast",
    },
  });
  const run = buildRun(["db.c.find()"], {
    outcomes: [ok({ result: first })],
    cancelled: false,
  });
  // 50 shown and one more fetched to know page 2 exists.
  assert.equal(run.sets[0].total, 51);
  const second = withPage(
    run,
    0,
    result({
      documents: docs(50),
      paging: { page: 1, pageSize: 50, hasMore: true, total: null },
    }),
  );
  assert.equal(second.sets[0].total, 101);
  assert.equal(second.sets[0].totalKind, "atLeast");
  // An exact total is never touched.
  const exact = withPage(
    run,
    0,
    result({
      documents: docs(10),
      paging: { page: 1, pageSize: 50, hasMore: false, total: 60 },
    }),
  );
  assert.equal(exact.sets[0].total, 60);
  assert.equal(exact.sets[0].totalKind, undefined);
});

test("a statement's notices go in the log, and a single statement with notices gets the log tab", () => {
  const notice = { severity: "NOTICE", message: "hello" };
  const write = result({ columns: [], rows: [], affected: 0 });
  const run = buildRun(["DO $$ BEGIN RAISE NOTICE 'hello'; END $$"], {
    outcomes: [ok({ result: write, rows: 0, notices: [notice] })],
    cancelled: false,
  });
  assert.equal(run.multi, true);
  assert.deepEqual(run.log[0].notices, [notice]);
  // Nothing to show but the log, where they are.
  assert.equal(run.shown, LOG);
  // A statement that failed after raising them keeps them beside its error.
  const raised = buildRun(["DO $$ ... $$"], {
    outcomes: [{ ...failed, notices: [notice] }],
    cancelled: false,
  });
  assert.deepEqual(raised.log[0].notices, [notice]);
  assert.equal(raised.log[0].error?.message, "boom");
  // None: nothing changes for a single statement.
  const plain = buildRun(["SELECT 1"], { outcomes: [ok()], cancelled: false });
  assert.equal(plain.multi, false);
  assert.equal("notices" in plain.log[0], false);
});

test("a lost kept connection is reported with the run, and a script that lost it opens on its log", () => {
  const run = buildRun(["SELECT 1"], {
    outcomes: [ok()],
    cancelled: false,
    lost: true,
  });
  // The chip beside the single result says it; there are no tabs to put it in.
  assert.equal(run.lost, true);
  assert.equal(run.shown, 0);
  assert.equal(
    buildRun(["SELECT 1"], { outcomes: [ok()], cancelled: false }).lost,
    undefined,
  );
  const script = buildRun(["SELECT 1", "SELECT 2"], {
    outcomes: [ok(), ok()],
    cancelled: false,
    lost: true,
  });
  assert.equal(script.shown, LOG);
});

test("notices the server raised past the cap are counted in the log entry", () => {
  const notice = { severity: "NOTICE", message: "n" };
  const write = result({ columns: [], rows: [], affected: 0 });
  const run = buildRun(["DO $$ ... $$", "SELECT 1"], {
    outcomes: [
      ok({
        result: write,
        rows: 0,
        notices: [notice],
        noticesDropped: 2900,
      }),
      ok(),
    ],
    cancelled: false,
  });
  assert.equal(run.log[0].noticesDropped, 2900);
  assert.equal("noticesDropped" in run.log[1], false);
});

test("once a kept session is over, only the results it made are out of reach", () => {
  const run = buildRun(["SELECT @x", "SELECT 1"], {
    outcomes: [ok(), ok()],
    cancelled: false,
  });
  run.sets[0].kept = true;
  assert.deepEqual(
    sessionOver(run).sets.map((s) => [s.kept, s.sessionBound]),
    [
      [undefined, true],
      [undefined, undefined],
    ],
  );
});
