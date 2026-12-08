// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { Notice } from "../components/Notices";
import { cancelFailed, failedOutcome, settleNotice } from "./jobNotice.ts";

const BUSY = "Dumping shop…";
const working = (): Notice[] => [
  {
    id: 1,
    tone: "busy",
    text: BUSY,
    action: { label: "Cancel", onClick() {} },
  },
  { id: 2, tone: "busy", text: "Other job…" },
];

test("a job that fails before its cancel request does keeps its failure", () => {
  let n = settleNotice(working(), 1, "busy", "Cancelling…");
  // The server dropped the connection: the job fails first, then the cancel request.
  const [tone, text] = failedOutcome(true, "Connection lost", "Dump failed");
  n = settleNotice(n, 1, tone, text);
  n = cancelFailed(n, 1, BUSY);
  assert.deepEqual(n[0], {
    id: 1,
    tone: "error",
    text: "Dump failed: Connection lost",
    action: undefined,
  });
  assert.equal(n[1].text, "Other job…");
});

test("a cancel that fails while the job runs goes back to the working text and keeps Cancel", () => {
  let n = settleNotice(working(), 1, "busy", "Cancelling…");
  n = cancelFailed(n, 1, BUSY);
  assert.equal(n[0].tone, "busy");
  assert.equal(n[0].text, BUSY);
  assert.equal(n[0].action?.label, "Cancel");
});

test("a job the user cancelled ends as a plain notice, not an error", () => {
  const msg = "Cancelled. The file was not written.";
  assert.deepEqual(failedOutcome(true, msg, "Dump failed"), ["ok", msg]);
  // Not cancelled by the user: the same text is still a failure.
  assert.deepEqual(failedOutcome(false, msg, "Dump failed"), [
    "error",
    `Dump failed: ${msg}`,
  ]);
});
