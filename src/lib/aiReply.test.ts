// Run with `pnpm test` (Node's built-in runner; no test dependency).
import assert from "node:assert/strict";
import { test } from "node:test";
import { splitReply } from "./aiReply.ts";

test("a run block becomes a runnable part on its database", () => {
  assert.deepEqual(
    splitReply("Try:\n```sql run db=shop\nSELECT 1\n```\nDone."),
    [
      { code: false, text: "Try:" },
      { code: true, text: "SELECT 1", run: true, db: "shop" },
      { code: false, text: "Done." },
    ],
  );
});

test("a plain code block is not a run", () => {
  assert.deepEqual(splitReply("```sql\nSELECT 1\n```"), [
    { code: true, text: "SELECT 1", run: false, db: undefined },
  ]);
});

test("a run block cut off before its closing fence never runs", () => {
  assert.deepEqual(splitReply("```sql run\nDELETE FROM logs\n"), [
    { code: true, text: "DELETE FROM logs", run: false, db: undefined },
  ]);
});
