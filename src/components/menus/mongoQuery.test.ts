// Run with `pnpm test` (Node's built-in runner; no test dependency).
import assert from "node:assert/strict";
import { test } from "node:test";
import {
  collectionRef,
  findByIdQuery,
  findRun,
  insertCopyQuery,
  shellLine,
  shellPretty,
  sortRun,
  templateQuery,
} from "./mongoQuery.ts";

// What the result view holds: canonical Extended JSON of every type.
const doc = {
  _id: { $oid: "65a1b2c3d4e5f60718293a4b" },
  name: 'Ann "A" Lee',
  age: { $numberInt: "31" },
  big: { $numberLong: "9007199254740993" },
  score: { $numberDouble: "1.5" },
  whole: { $numberDouble: "2.0" },
  dec: { $numberDecimal: "1.25" },
  at: { $date: { $numberLong: "1704164645000" } },
  far: { $date: { $numberLong: "300000000000000" } },
  tags: ["x", "y"],
  profile: { level: { $numberInt: "3" }, ok: true, none: null },
  raw: { $binary: { base64: "AQID", subType: "00" } },
  id: { $binary: { base64: "Ej5FZ+ibEtOkVkJmFBdAAA==", subType: "04" } },
  ts: { $timestamp: { t: 1, i: 2 } },
  re: { $regularExpression: { pattern: "^a/b[/]\n", options: "i" } },
  "odd key": { $minKey: 1 },
  max: { $maxKey: 1 },
};

test("canonical values are written as the shell's constructors", () => {
  assert.equal(
    shellLine(doc),
    '{ _id: ObjectId("65a1b2c3d4e5f60718293a4b"), name: "Ann \\"A\\" Lee", age: 31, ' +
      'big: NumberLong("9007199254740993"), score: 1.5, whole: 2.0, dec: NumberDecimal("1.25"), ' +
      'at: ISODate("2024-01-02T03:04:05.000Z"), far: new Date(300000000000000), tags: ["x", "y"], ' +
      "profile: { level: 3, ok: true, none: null }, " +
      'raw: BinData(0, "AQID"), id: UUID("123e4567-e89b-12d3-a456-426614174000"), ' +
      "ts: Timestamp(1, 2), re: /^a\\/b[/]\\n/i, " +
      '"odd key": MinKey(), max: MaxKey() }',
  );
  assert.equal(shellLine({}), "{}");
  assert.equal(shellLine([]), "[]");
  assert.equal(shellLine({ $numberDouble: "NaN" }), "NaN");
  assert.equal(shellLine({ $numberDouble: "1e21" }), "1e21");
  assert.equal(shellLine({ $numberDouble: "-Infinity" }), "-Infinity");
  // A wrapper the shell has no constructor for stays an Extended JSON object, which the parser reads.
  assert.equal(shellLine({ $code: "x" }), '{ $code: "x" }');
  assert.equal(shellLine({ $oid: 5 }), "{ $oid: 5 }");
});

test("long values break over lines, constructors stay whole", () => {
  assert.equal(shellPretty({ a: 1 }), "{ a: 1 }");
  const text = shellPretty({
    name: "x".repeat(40),
    other: "y".repeat(40),
    nested: { id: { $oid: "65a1b2c3d4e5f60718293a4b" } },
  });
  assert.equal(
    text,
    `{\n  name: "${"x".repeat(40)}",\n  other: "${"y".repeat(40)}",\n  nested: { id: ObjectId("65a1b2c3d4e5f60718293a4b") }\n}`,
  );
});

test("collections are named like the shell does", () => {
  assert.equal(collectionRef("users"), "db.users");
  assert.equal(collectionRef("my-users"), 'db.getCollection("my-users")');
  assert.equal(
    collectionRef("system.users"),
    'db.getCollection("system.users")',
  );
  assert.equal(collectionRef("9lives"), 'db.getCollection("9lives")');
});

test("generated queries are shell statements", () => {
  const id = { $oid: "65a1b2c3d4e5f60718293a4b" };
  assert.equal(
    findRun("users", { _id: id }),
    'db.users.find({ _id: ObjectId("65a1b2c3d4e5f60718293a4b") }).limit(100)',
  );
  assert.equal(
    findRun("a-b", { n: { $gt: { $numberLong: "5" } } }, { age: -1 }),
    'db.getCollection("a-b").find({ n: { $gt: NumberLong("5") } }).sort({ age: -1 }).limit(100)',
  );
  assert.equal(
    sortRun(
      {
        command: "aggregate",
        collection: "orders",
        filter: {},
        pipeline: [{ $match: { a: 1 } }],
        projected: false,
      },
      "total",
      -1,
    ),
    "db.orders.aggregate([{ $match: { a: 1 } }, { $sort: { total: -1 } }])",
  );
  assert.equal(
    findByIdQuery("users", doc),
    'db.users.find({ _id: ObjectId("65a1b2c3d4e5f60718293a4b") })',
  );
  const copy = insertCopyQuery("users", { _id: id, a: 1 });
  assert.equal(copy, "db.users.insertOne({ a: 1 })");
  assert.ok(!insertCopyQuery("users", doc).includes("_id"));
  assert.equal(
    templateQuery("find", "users"),
    "db.users.find({}, {}).sort({ _id: -1 }).limit(100)",
  );
  assert.equal(
    templateQuery("aggregate", "users"),
    'db.users.aggregate([\n  { $match: {} },\n  { $group: { _id: "$field", count: { $sum: 1 } } },\n  { $sort: { count: -1 } }\n])',
  );
  // The write templates match a field named "field", not everything.
  assert.equal(
    templateQuery("insertOne", "users"),
    'db.users.insertOne({ field: "value" })',
  );
  assert.equal(
    templateQuery("updateMany", "users"),
    'db.users.updateMany({ field: "value" }, { $set: { field: "new value" } })',
  );
  assert.equal(
    templateQuery("deleteMany", "users"),
    'db.users.deleteMany({ field: "value" })',
  );
});
