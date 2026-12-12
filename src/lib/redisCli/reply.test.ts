// Run with `pnpm test` (Node's built-in runner; no test dependency).
import assert from "node:assert/strict";
import { test } from "node:test";
import type { Reply } from "../types.ts";
import {
  appendReply,
  escapeText,
  formatReply,
  type Line,
  replyToResult,
  tableReply,
} from "./reply.ts";

const lineText = (lines: Line[]) =>
  lines.map((l) => l.map((s) => s.text).join("")).join("\n");
const bulk = (v: string): Reply => ({ t: "bulk", v, bin: false });
const int = (v: number): Reply => ({ t: "int", v: String(v) });
const text = (r: Reply, limit?: number) =>
  lineText(formatReply(r, limit).lines);

test("scalars print like redis-cli", () => {
  assert.equal(text(int(3)), "(integer) 3");
  assert.equal(text({ t: "nil" }), "(nil)");
  assert.equal(text({ t: "status", v: "OK" }), "OK");
  assert.equal(text(bulk("hello")), '"hello"');
  assert.equal(text({ t: "double", v: "1.5" }), "(double) 1.5");
  assert.equal(text({ t: "bool", v: true }), "(true)");
  assert.equal(
    text({ t: "big", v: "123456789012345678901" }),
    "(big number) 123456789012345678901",
  );
  assert.equal(
    text({ t: "error", v: "WRONGTYPE Operation" }),
    "(error) WRONGTYPE Operation",
  );
});

test("strings are quoted and escaped, readable text is not", () => {
  assert.equal(
    escapeText('a"b\\c\nd\te\r\x07\x08\x01\x7f'),
    'a\\"b\\\\c\\nd\\te\\r\\a\\b\\x01\\x7f',
  );
  assert.equal(text(bulk('김민준 "님"')), '"김민준 \\"님\\""');
  // Binary text arrives escaped already: shown as it is.
  assert.equal(text({ t: "bulk", v: "\\xff\\xfe", bin: true }), '"\\xff\\xfe"');
  assert.equal(
    text({ t: "bulk", v: "abc", bin: false, cut: 5000000 }),
    '"abc" … [5000000 bytes]',
  );
});

test("arrays are numbered, right-aligned, and nested ones sit under their index", () => {
  assert.equal(
    text({ t: "array", v: [bulk("a"), bulk("b")] }),
    '1) "a"\n2) "b"',
  );
  const ten: Reply = {
    t: "array",
    v: Array.from({ length: 10 }, (_, i) => int(i)),
  };
  const lines = text(ten).split("\n");
  assert.equal(lines[0], " 1) (integer) 0");
  assert.equal(lines[9], "10) (integer) 9");
  assert.equal(
    text({
      t: "array",
      v: [
        { t: "array", v: [bulk("a"), { t: "double", v: "1" }] },
        { t: "array", v: [bulk("b"), { t: "double", v: "2" }] },
        { t: "nil" },
      ],
    }),
    '1) 1) "a"\n   2) (double) 1\n2) 1) "b"\n   2) (double) 2\n3) (nil)',
  );
  // SCAN's [cursor, [keys]].
  assert.equal(
    text({
      t: "array",
      v: [bulk("17"), { t: "array", v: [bulk("k1"), bulk("k2")] }],
    }),
    '1) "17"\n2) 1) "k1"\n   2) "k2"',
  );
});

test("RESP3 maps and sets have their own marks", () => {
  assert.equal(
    text({
      t: "map",
      v: [
        [bulk("name"), bulk("Kim")],
        [bulk("age"), int(30)],
      ],
    }),
    '1# "name" => "Kim"\n2# "age" => (integer) 30',
  );
  assert.equal(text({ t: "set", v: [bulk("a"), bulk("b")] }), '1~ "a"\n2~ "b"');
  assert.equal(
    text({ t: "map", v: [[bulk("k"), { t: "array", v: [int(1), int(2)] }]] }),
    '1# "k" => 1) (integer) 1\n   2) (integer) 2',
  );
});

test("empty collections say so", () => {
  assert.equal(text({ t: "array", v: [] }), "(empty array)");
  assert.equal(text({ t: "set", v: [] }), "(empty set)");
  assert.equal(text({ t: "map", v: [] }), "(empty hash)");
});

test("a limit cuts the top-level elements and counts what it hid", () => {
  const items: Reply = {
    t: "array",
    v: Array.from({ length: 250 }, (_, i) => int(i)),
  };
  const cut = formatReply(items, 100);
  assert.equal(cut.lines.length, 100);
  assert.equal(cut.hidden, 150);
  // Numbering is padded for all 250, so the lines do not shift when the rest shows.
  assert.equal(lineText(cut.lines).split("\n")[0], "  1) (integer) 0");
  assert.equal(formatReply(items).hidden, 0);
  assert.equal(formatReply(int(1), 100).hidden, 0);
});

test("only short one-line strings can name a key", () => {
  const keys = (r: Reply) =>
    formatReply(r)
      .lines.flat()
      .flatMap((s) => (s.key === undefined ? [] : [s.key]));
  assert.deepEqual(
    keys({
      t: "array",
      v: [bulk("user:1"), bulk("a\nb"), bulk("x".repeat(201))],
    }),
    ["user:1"],
  );
  assert.deepEqual(keys({ t: "bulk", v: "\\xff", bin: true }), []);
  assert.deepEqual(keys({ t: "map", v: [[bulk("f"), bulk("v")]] }), ["f", "v"]);
  assert.deepEqual(keys(int(1)), []);
});

test("pages follow each other; a union skips what was shown", () => {
  const a: Reply = { t: "array", v: [bulk("a"), bulk("b")] };
  const b: Reply = { t: "array", v: [bulk("b"), bulk("c")] };
  assert.deepEqual(appendReply(a, b, false), {
    t: "array",
    v: [bulk("a"), bulk("b"), bulk("b"), bulk("c")],
  });
  assert.deepEqual(appendReply(a, b, true), {
    t: "array",
    v: [bulk("a"), bulk("b"), bulk("c")],
  });
  const m1: Reply = { t: "map", v: [[bulk("f1"), bulk("1")]] };
  const m2: Reply = {
    t: "map",
    v: [
      [bulk("f1"), bulk("1")],
      [bulk("f2"), bulk("2")],
    ],
  };
  assert.equal((appendReply(m1, m2, true) as { v: unknown[] }).v.length, 2);
  // Pairs of ZRANGE WITHSCORES compare whole.
  const pair = (m: string, s: string): Reply => ({
    t: "array",
    v: [bulk(m), { t: "double", v: s }],
  });
  const z = appendReply(
    { t: "array", v: [pair("a", "1")] },
    { t: "array", v: [pair("a", "1"), pair("a", "2")] },
    true,
  );
  assert.equal((z as { v: unknown[] }).v.length, 2);
  // A reply of another shape replaces the page.
  assert.deepEqual(appendReply(a, int(1), true), int(1));
});

test("a SCAN reply shows as its items", () => {
  const scan: Reply = {
    t: "array",
    v: [bulk("17"), { t: "array", v: [bulk("k1"), bulk("k2")] }],
  };
  assert.deepEqual(tableReply(scan, "scan 0 count 10"), {
    t: "array",
    v: [bulk("k1"), bulk("k2")],
  });
  assert.deepEqual(tableReply(scan, "SSCAN s 0"), {
    t: "array",
    v: [bulk("k1"), bulk("k2")],
  });
  const hscan: Reply = {
    t: "array",
    v: [
      bulk("0"),
      { t: "array", v: [bulk("f1"), bulk("v1"), bulk("f2"), bulk("v2")] },
    ],
  };
  assert.deepEqual(tableReply(hscan, "HSCAN h 0"), {
    t: "map",
    v: [
      [bulk("f1"), bulk("v1")],
      [bulk("f2"), bulk("v2")],
    ],
  });
  // Any other command's array is its own table.
  assert.deepEqual(tableReply(scan, "LRANGE l 0 1"), scan);
});

test("replies become result grids", () => {
  const map = replyToResult({
    t: "map",
    v: [
      [bulk("f"), int(1)],
      [bulk("g"), { t: "nil" }],
    ],
  });
  assert.deepEqual(map.columns, ["key", "value"]);
  assert.deepEqual(map.rows, [
    ["f", 1],
    ["g", null],
  ]);

  const list = replyToResult({ t: "array", v: [bulk("a"), int(2)] });
  assert.deepEqual(list.columns, ["value"]);
  assert.deepEqual(list.rows, [["a"], [2]]);

  const pairs = replyToResult({
    t: "array",
    v: [
      { t: "array", v: [bulk("m1"), { t: "double", v: "1.5" }] },
      { t: "array", v: [bulk("m2"), { t: "double", v: "2" }] },
    ],
  });
  assert.deepEqual(pairs.columns, ["1", "2"]);
  assert.deepEqual(pairs.rows, [
    ["m1", 1.5],
    ["m2", 2],
  ]);

  const one = replyToResult(int(7));
  assert.deepEqual(one.rows, [[7]]);
  // Integers beyond 2^53 stay text; nothing else is lost.
  assert.deepEqual(replyToResult({ t: "int", v: "9007199254740993" }).rows, [
    ["9007199254740993"],
  ]);
  // Nested values stay structured for the grid's JSON cell.
  assert.deepEqual(
    replyToResult({ t: "array", v: [{ t: "array", v: [int(1)] }, bulk("x")] })
      .rows,
    [[[1]], ["x"]],
  );
});
