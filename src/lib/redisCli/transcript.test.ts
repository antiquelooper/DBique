import assert from "node:assert/strict";
import { test } from "node:test";
import type { CliOutput, Reply } from "../types.ts";
import {
  addPage,
  blank,
  executedNote,
  isClear,
  MAX_ENTRIES,
  patchEntry,
  pushEntry,
} from "./transcript.ts";

const bulk = (v: string): Reply => ({ t: "bulk", v, bin: false });
const page = (over: Partial<CliOutput>): CliOutput => ({
  reply: { t: "array", v: [] },
  executed: null,
  more: null,
  join: "alone",
  truncated: false,
  elapsedMs: 1,
  ...over,
});
const items = (e: ReturnType<typeof blank>) =>
  (e.parts[0].reply as { v: unknown[] }).v;

test("pages of one command show as one reply", () => {
  let e = blank(1, "LRANGE l 0 -1", "0");
  e = addPage(
    e,
    page({
      reply: { t: "array", v: [bulk("a"), bulk("b")] },
      executed: "LRANGE l 0 99",
      more: "100",
      join: "append",
    }),
  );
  assert.equal(e.state, "done");
  assert.equal(e.more, "100");
  e = addPage(
    e,
    page({
      reply: { t: "array", v: [bulk("c")] },
      executed: "LRANGE l 100 199",
      join: "append",
    }),
  );
  assert.equal(e.parts.length, 1);
  assert.equal(items(e).length, 3);
  assert.deepEqual(e.parts[0].executed, ["LRANGE l 0 99", "LRANGE l 100 199"]);
  assert.equal(e.more, null);
  assert.equal(e.elapsedMs, 2);
});

test("a union skips elements a SCAN returned twice", () => {
  let e = blank(1, "KEYS a*", "0");
  e = addPage(
    e,
    page({
      reply: { t: "array", v: [bulk("a1"), bulk("a2")] },
      join: "union",
      more: "5",
    }),
  );
  e = addPage(
    e,
    page({ reply: { t: "array", v: [bulk("a2"), bulk("a3")] }, join: "union" }),
  );
  assert.deepEqual(items(e), [bulk("a1"), bulk("a2"), bulk("a3")]);
});

test("a SCAN typed as is gets a part per page", () => {
  let e = blank(1, "SCAN 0", "0");
  e = addPage(e, page({ reply: bulk("x"), more: "9" }));
  e = addPage(e, page({ reply: bulk("y"), executed: "SCAN 9", more: null }));
  assert.equal(e.parts.length, 2);
  assert.deepEqual(
    e.parts.map((p) => p.executed),
    [[], ["SCAN 9"]],
  );
});

test("truncation sticks once a page was cut", () => {
  let e = blank(1, "SUNION a", "0");
  e = addPage(e, page({ join: "append", truncated: true }));
  e = addPage(e, page({ join: "append" }));
  assert.equal(e.parts[0].truncated, true);
});

test("the grey line names what was sent", () => {
  assert.equal(executedNote([]), null);
  assert.equal(executedNote(["HSCAN h 0 COUNT 100"]), "→ HSCAN h 0 COUNT 100");
  assert.equal(
    executedNote([
      "HSCAN h 0 COUNT 100",
      "HSCAN h 7 COUNT 100",
      "HSCAN h 9 COUNT 100",
    ]),
    "→ HSCAN h 0 COUNT 100 … HSCAN h 9 COUNT 100 (3)",
  );
});

test("the transcript keeps the newest entries and patches one by id", () => {
  let entries = [] as ReturnType<typeof blank>[];
  for (let i = 0; i < MAX_ENTRIES + 5; i++)
    entries = pushEntry(entries, blank(i, `GET k${i}`, "0"));
  assert.equal(entries.length, MAX_ENTRIES);
  assert.equal(entries[0].id, 5);
  const patched = patchEntry(entries, 10, (e) => ({ ...e, expanded: true }));
  assert.equal(patched.filter((e) => e.expanded).length, 1);
  assert.equal(patched.find((e) => e.id === 10)?.expanded, true);
});

test("clear is the CLI's own command", () => {
  assert.equal(isClear("clear"), true);
  assert.equal(isClear("  CLEAR "), true);
  assert.equal(isClear("clear x"), false);
  assert.equal(isClear("GET clear"), false);
});
