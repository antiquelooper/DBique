// Run with `pnpm test`. A `|` in a sample marks the caret.
import assert from "node:assert/strict";
import { test } from "node:test";
import { type MongoContext, mongoContext } from "./mongo.ts";

const ctx = (sample: string): MongoContext => {
  const [before, after = ""] = sample.split("|");
  return mongoContext(before + after, before.length);
};

/** The fields of `expected` that the context has, so tests need not spell out offsets. */
const has = (sample: string, expected: Record<string, unknown>) => {
  const actual = ctx(sample) as unknown as Record<string, unknown>;
  for (const [key, value] of Object.entries(expected)) {
    assert.deepEqual(actual[key], value, `${sample}: ${key}`);
  }
};

const FIELD = ["field"];
const QUERY = ["field", "queryOp"];

test("db. offers collections and database methods", () => {
  has("db.|", { kind: "dbMember" });
  has("db.us|", { kind: "dbMember" });
  const sample = "db.us|ers";
  const at = ctx(sample) as { from: number; to: number };
  assert.equal(sample.replace("|", "").slice(at.from, at.to), "users");
  // Another object's member is not a database member.
  has("x.db.|", { kind: "none" });
});

test("a collection offers its methods, and so does a cursor", () => {
  has("db.users.|", { kind: "method", collection: "users", cursor: false });
  has("db.users.fi|", { kind: "method", collection: "users", cursor: false });
  has("db.users.find({}).|", {
    kind: "method",
    collection: "users",
    cursor: true,
  });
  has("db.users.find({}).sort({ a: 1 }).|", {
    kind: "method",
    collection: "users",
    cursor: true,
  });
  has('db.getCollection("my-coll").|', {
    kind: "method",
    collection: "my-coll",
    cursor: false,
  });
  has('db["my-coll"].|', { kind: "method", collection: "my-coll" });
  has('db.getCollection("my-coll").find().|', {
    kind: "method",
    collection: "my-coll",
    cursor: true,
  });
  // Only calls that return a cursor chain.
  has("db.users.countDocuments({}).|", { kind: "none" });
});

test("collection names go inside the string that names one", () => {
  has('db.getCollection("|', { kind: "collection" });
  has('db.getCollection("us|")', { kind: "collection" });
  has('{"find": "|"}', { kind: "collection" });
  has('{ "aggregate": "or|", "pipeline": [] }', { kind: "collection" });
  has("{'find': '|'}", { kind: "collection" });
  // Not for other strings.
  has('{"find": "users", "filter": {"name": "|"}}', { kind: "none" });
  has('db.users.find({ name: "|" })', { kind: "none" });
  has('db.users.distinct("|")', { kind: "none" });
  const sample = '{"find": "us|ers"}';
  const at = ctx(sample) as { from: number; to: number };
  assert.equal(sample.replace("|", "").slice(at.from, at.to), "users");
});

test("a filter object takes field paths and query operators", () => {
  has("db.users.find({ | })", {
    kind: "key",
    offer: QUERY,
    collection: "users",
    quoted: false,
    json: false,
  });
  has("db.users.find({ na| })", { kind: "key", offer: QUERY });
  has("db.users.find({ name: 'a', | })", { kind: "key", offer: QUERY });
  has("db.users.find({ $an| })", { kind: "key", offer: QUERY });
  has('db.users.find({ "na|" })', { kind: "key", offer: QUERY, quoted: true });
  has("db.users.findOne({ | })", { kind: "key", offer: QUERY });
  has("db.users.deleteMany({ | })", { kind: "key", offer: QUERY });
  has("db.users.updateOne({ | }, { $set: { a: 1 } })", {
    kind: "key",
    offer: QUERY,
  });
  has("db.users.countDocuments({ | })", { kind: "key", offer: QUERY });
});

test("a dotted path is one key", () => {
  const sample = "db.users.find({ address.ci| })";
  const at = ctx(sample) as { from: number; to: number };
  assert.equal(ctx(sample).kind, "key");
  assert.equal(sample.replace("|", "").slice(at.from, at.to), "address.ci");
});

test("the object of a field takes comparison operators", () => {
  has("db.users.find({ age: { | } })", { kind: "key", offer: ["cmpOp"] });
  has("db.users.find({ age: { $gt: 3, | } })", {
    kind: "key",
    offer: ["cmpOp"],
  });
  has("db.users.find({ age: { $not: { | } } })", {
    kind: "key",
    offer: ["cmpOp"],
  });
  has("db.users.find({ tags: { $elemMatch: { | } } })", {
    kind: "key",
    offer: QUERY,
  });
  has("db.users.find({ $and: [ { | } ] })", { kind: "key", offer: QUERY });
  has("db.users.find({ $or: [ { a: 1 }, { | } ] })", {
    kind: "key",
    offer: QUERY,
  });
});

test("values and the spot after a key get nothing", () => {
  has("db.users.find({ age: | })", { kind: "none" });
  has("db.users.find({ age: 1|", { kind: "none" });
  has("db.users.find({ name | })", { kind: "none" });
  has("db.users.find({ a: { $in: [|] } })", { kind: "none" });
  has("db.users.find(|)", { kind: "none" });
  has("|", { kind: "none" });
});

test("projection and sort take field names only", () => {
  has("db.users.find({}, { | })", {
    kind: "key",
    offer: FIELD,
    collection: "users",
  });
  has("db.users.find({}).sort({ | })", {
    kind: "key",
    offer: FIELD,
    collection: "users",
  });
  has("db.users.find({}).sort({ a: 1 }).limit(2).sort({ | })", {
    kind: "key",
    offer: FIELD,
    collection: "users",
  });
  has("db.users.find().projection({ | })", { kind: "key", offer: FIELD });
  has("db.users.insertOne({ | })", { kind: "key", offer: FIELD });
});

test("an update document takes update operators, then fields", () => {
  has("db.users.updateOne({ a: 1 }, { | })", {
    kind: "key",
    offer: ["updateOp"],
  });
  has("db.users.updateMany({}, { $set: { | } })", {
    kind: "key",
    offer: FIELD,
    collection: "users",
  });
  has("db.users.findOneAndUpdate({}, { $inc: { | } })", {
    kind: "key",
    offer: FIELD,
  });
});

test("a pipeline takes stages, and $match takes a filter", () => {
  has("db.users.aggregate([{ | }])", {
    kind: "key",
    offer: ["stage"],
    collection: "users",
  });
  has("db.users.aggregate([{ $match: { a: 1 } }, { | }])", {
    kind: "key",
    offer: ["stage"],
  });
  has("db.users.aggregate([{ $match: { | } }])", {
    kind: "key",
    offer: QUERY,
    collection: "users",
  });
  has("db.users.aggregate([{ $sort: { | } }])", { kind: "key", offer: FIELD });
  has("db.users.aggregate([{ $project: { | } }])", {
    kind: "key",
    offer: FIELD,
  });
  // $group names its own output fields.
  has("db.users.aggregate([{ $group: { | } }])", { kind: "none" });
});

test("a $field string in a pipeline names a field", () => {
  has('db.users.aggregate([{ $group: { _id: "$|" } }])', {
    kind: "fieldRef",
    collection: "users",
  });
  has('db.users.aggregate([{ $group: { t: { $sum: "$pr|" } } }])', {
    kind: "fieldRef",
  });
  has('db.users.aggregate([{ $project: { n: { $concat: ["$a", "$|"] } } }])', {
    kind: "fieldRef",
  });
  // Outside a pipeline a string is just a string.
  has('db.users.find({ name: "$|" })', { kind: "none" });
  has('db.users.aggregate([{ $group: { _id: "a|" } }])', { kind: "none" });
  const sample = 'db.users.aggregate([{ $group: { _id: "$na|me" } }])';
  const at = ctx(sample) as { from: number; to: number };
  assert.equal(sample.replace("|", "").slice(at.from, at.to), "$name");
});

test("JSON command documents work the same way", () => {
  has('{"find": "users", "filter": {"|"}}', {
    kind: "key",
    offer: QUERY,
    collection: "users",
    quoted: true,
    json: true,
  });
  has('{"find": "users", "filter": { | }}', {
    kind: "key",
    offer: QUERY,
    quoted: false,
    json: true,
  });
  has('{"find": "users", "filter": {"age": {"|"}}}', {
    kind: "key",
    offer: ["cmpOp"],
  });
  has('{"find": "users", "projection": {"|"}, "limit": 5}', {
    kind: "key",
    offer: FIELD,
  });
  has('{"find": "users", "sort": {"|"}}', { kind: "key", offer: FIELD });
  has('{"aggregate": "orders", "pipeline": [{"|"}], "cursor": {}}', {
    kind: "key",
    offer: ["stage"],
    collection: "orders",
  });
  has('{"aggregate": "orders", "pipeline": [{"$match": {"|"}}]}', {
    kind: "key",
    offer: QUERY,
    collection: "orders",
  });
  has('{"aggregate": "orders", "pipeline": [{"$group": {"_id": "$|"}}]}', {
    kind: "fieldRef",
    collection: "orders",
  });
  has('{"update": "users", "updates": [{"q": {"|"}}]}', {
    kind: "key",
    offer: QUERY,
  });
  has('{"update": "users", "updates": [{"q": {}, "u": {"$set": {"|"}}}]}', {
    kind: "key",
    offer: FIELD,
    collection: "users",
  });
  has('{"update": "users", "updates": [{"q": {}, "u": {"|"}}]}', {
    kind: "key",
    offer: ["updateOp"],
  });
  has('{"delete": "users", "deletes": [{"q": {"|"}, "limit": 1}]}', {
    kind: "key",
    offer: QUERY,
  });
  has('{"find": "users", "filter": {"$and": [{"|"}]}}', {
    kind: "key",
    offer: QUERY,
  });
  // Keys of the command itself are not fields.
  has('{"find": "users", "|"}', { kind: "none" });
  has('{"|"}', { kind: "none" });
});

test("comments get nothing", () => {
  has("db.users.find({ // na|\n})", { kind: "none" });
  has("db.users.find({ /* na| */ })", { kind: "none" });
  has("db.users.find({ a: 1 }) // db.|", { kind: "none" });
});

test("a second statement starts afresh", () => {
  has("db.users.find({});\ndb.orders.find({ | })", {
    kind: "key",
    collection: "orders",
  });
});
