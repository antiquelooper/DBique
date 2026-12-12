// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { NO_CHANGES, setCell } from "../../lib/editing.ts";
import {
  addressable,
  effective,
  keepTypes,
  mongoEditing,
  plainText,
  setDocument,
} from "./mongo.ts";

const int = (n: number) => ({ $numberInt: String(n) });
const long = (n: string) => ({ $numberLong: n });
const doc = { _id: { $oid: "0123456789abcdef01234567" }, n: int(1), s: "x" };

// A target for a `find` result of one document, as the grid would get it.
async function target(
  document: unknown = doc,
  columns = ["_id", "n", "s", "a.b", "$op"],
) {
  const ctx = {
    conn: { database: "d" },
    query: '{"find":"c"}',
    result: { columns, documents: [document] },
  } as never;
  const support = await mongoEditing.prepare(ctx);
  assert.ok("target" in support);
  return support.target;
}

test("only plain top-level fields except _id are editable", async () => {
  const t = await target();
  assert.deepEqual([0, 1, 2, 3, 4].map(t.gridKey), [
    null,
    "n",
    "s",
    null,
    null,
  ]);
  assert.equal(addressable("a.b"), false);
  assert.equal(addressable("$set"), false);
});

test("typed text keeps the stored BSON type and rejects what does not fit", async () => {
  const t = await target();
  assert.deepEqual(t.fromText(0, "n", " 42 "), int(42));
  assert.deepEqual(t.fromText(0, "s", "42"), "42");
  assert.throws(() => t.fromText(0, "n", "1.5"));
  assert.throws(() => t.fromText(0, "n", "2147483648"));
  assert.throws(() => t.fromText(0, "missing", "1"));
});

test("dates and ObjectIds parse from their text", async () => {
  const stored = {
    _id: 1,
    d: { $date: { $numberLong: "0" } },
    o: { $oid: "0123456789abcdef01234567" },
  };
  const t = await target(stored, ["_id", "d", "o"]);
  assert.deepEqual(t.fromText(0, "d", "2020-01-02T03:04:05Z"), {
    $date: { $numberLong: "1577934245000" },
  });
  assert.throws(() => t.fromText(0, "d", "2020-02-30"));
  assert.deepEqual(t.fromText(0, "o", "0123456789ABCDEF01234568"), {
    $oid: "0123456789abcdef01234568",
  });
  assert.throws(() => t.fromText(0, "o", "xyz"));
});

test("an Int64 stays Int64 when only a neighbour changed", () => {
  const stored = { a: long("9007199254740993"), b: 1 };
  const edited = { a: { $numberLong: "9007199254740993" }, b: 2 };
  assert.deepEqual(keepTypes(stored, edited), {
    a: long("9007199254740993"),
    b: 2,
  });
  // A changed number keeps the width of the one it replaces when it fits.
  assert.deepEqual(keepTypes({ n: int(1) }, { n: long("7") }), { n: int(7) });
});

test("plainText spells scalars as one line", () => {
  assert.equal(plainText("a"), "a");
  assert.equal(plainText("a\nb"), undefined);
  assert.equal(plainText(int(5)), "5");
  assert.equal(
    plainText({ $date: { $numberLong: "0" } }),
    "1970-01-01T00:00:00.000Z",
  );
  assert.equal(plainText(null), undefined);
});

test("a document that is edited back to the stored one is no change", () => {
  const stored = { a: 1 };
  let p = setDocument(NO_CHANGES, 0, stored, { a: 2 });
  assert.deepEqual(effective(stored, p, 0), { a: 2 });
  p = setDocument(p, 0, stored, { a: 1 });
  assert.equal(p.replaced.size, 0);
  assert.equal(p.cells.size, 0);
});

test("field edits apply on top of the document, by dotted path", () => {
  const p = setCell(setCell(NO_CHANGES, 0, "x.y", 5), 0, "z", "k");
  assert.deepEqual(effective({ x: { y: 1 }, z: 0 }, p, 0), {
    x: { y: 5 },
    z: "k",
  });
});
