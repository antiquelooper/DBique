// Run with `pnpm test` (Node's built-in runner; no test dependency).
import assert from "node:assert/strict";
import { test } from "node:test";
import { mongoExplain, mongoStatementAt, splitMongo } from "./mongoText.ts";

const texts = (code: string) =>
  splitMongo(code).map((r) => code.slice(r.start, r.end));

test("statements end at a semicolon or a blank line", () => {
  assert.deepEqual(texts("db.a.find(); db.b.find();"), [
    "db.a.find()",
    "db.b.find()",
  ]);
  assert.deepEqual(texts("db.a.find()\n\ndb.b.find()"), [
    "db.a.find()",
    "db.b.find()",
  ]);
  // A blank line may hold blanks, and several in a row are one separator.
  assert.deepEqual(texts("use shop\n \t \r\n\n\ndb.a.find()"), [
    "use shop",
    "db.a.find()",
  ]);
  assert.deepEqual(texts(";;\n ; db.a.find() ;;"), ["db.a.find()"]);
  assert.deepEqual(texts("  \n "), []);
  assert.deepEqual(texts(""), []);
});

test("lines of one call chain are one statement", () => {
  const code = "db.users\n  .find({ a: 1 })\n  .sort({ b: 1 })\n  .limit(5)";
  assert.deepEqual(texts(code), [code]);
  // Without a separator the next line belongs to the same statement; the backend says so.
  assert.deepEqual(texts("db.a.find()\ndb.b.find()"), [
    "db.a.find()\ndb.b.find()",
  ]);
});

test("a blank line or a semicolon inside brackets does not split", () => {
  const code =
    "db.orders.aggregate([\n  { $match: { a: 1 } },\n\n  { $limit: 5 }; \n])";
  assert.deepEqual(texts(code), [code]);
  assert.deepEqual(texts("db.a.find({\n\n a: 1 })\n\nuse x"), [
    "db.a.find({\n\n a: 1 })",
    "use x",
  ]);
});

test("strings, comments and regular expressions are not code", () => {
  assert.deepEqual(texts("db.a.find({ s: 'x;y' }); db.b.find()"), [
    "db.a.find({ s: 'x;y' })",
    "db.b.find()",
  ]);
  // An unterminated quote ends at its line, so a typo does not swallow the rest of the text.
  assert.deepEqual(texts('use "open\n\ndb.b.find()'), [
    'use "open',
    "db.b.find()",
  ]);
  assert.deepEqual(
    texts('db.a.find({ s: "a;b" }); db.b.find({ s: `c;\n\nd` })'),
    ['db.a.find({ s: "a;b" })', "db.b.find({ s: `c;\n\nd` })"],
  );
  assert.deepEqual(
    texts("// one; two\ndb.a.find() /* x;\n\ny */; db.b.find()"),
    ["db.a.find()", "db.b.find()"],
  );
  // A regular expression may hold quotes, brackets and semicolons.
  assert.deepEqual(texts("db.a.find({ s: /[;')]\\/x/i }); db.b.find()"), [
    "db.a.find({ s: /[;')]\\/x/i })",
    "db.b.find()",
  ]);
  // A comment alone is no statement; one inside a statement stays.
  assert.deepEqual(texts("// nothing\n/* here */"), []);
  assert.deepEqual(texts("db.a.find(\n// why\n{})"), [
    "db.a.find(\n// why\n{})",
  ]);
  assert.deepEqual(texts("http://x\n\ndb.a.find()"), ["http:", "db.a.find()"]);
});

test("a JSON command document is one statement", () => {
  const doc = '{\n  "find": "a",\n\n  "filter": {}\n}';
  assert.deepEqual(texts(doc), [doc]);
  assert.deepEqual(texts(`${doc};\n\n${doc}`), [doc, doc]);
  // Two documents with nothing between are two statements; text after one starts another.
  assert.deepEqual(texts('{"find": "a"}\n{"find": "b"}'), [
    '{"find": "a"}',
    '{"find": "b"}',
  ]);
  assert.deepEqual(texts('{"ping": 1} db.a.find()'), [
    '{"ping": 1}',
    "db.a.find()",
  ]);
});

test("offsets are UTF-16 indexes", () => {
  const code = "db.한.find({ a: '😀' }); db.b.find()";
  const [first, second] = splitMongo(code);
  assert.equal(code.slice(first.start, first.end), "db.한.find({ a: '😀' })");
  assert.equal(code.slice(second.start, second.end), "db.b.find()");
});

test("the caret belongs to the last statement that starts before it", () => {
  const code = "db.a.find();\n\n// second\ndb.b.find()\n\n";
  const at = (offset: number) => {
    const r = mongoStatementAt(code, offset);
    return r && code.slice(r.start, r.end);
  };
  assert.equal(at(0), "db.a.find()");
  assert.equal(at(5), "db.a.find()");
  // Blank lines and the comment after a statement still mean that statement.
  assert.equal(at(13), "db.a.find()");
  assert.equal(at(20), "db.a.find()");
  assert.equal(at(code.indexOf("db.b") + 2), "db.b.find()");
  assert.equal(at(code.length), "db.b.find()");
  assert.equal(mongoStatementAt("// only a comment", 3), null);
  // Before the first statement is the first.
  assert.equal(mongoStatementAt("\n\n db.a.find()", 0)?.start, 3);
});

test("explain wraps a statement without running anything else", () => {
  assert.equal(
    mongoExplain("db.users.find({ a: 1 });"),
    'db.users.find({ a: 1 }).explain("executionStats")',
  );
  assert.equal(
    mongoExplain('db.getCollection("a").aggregate([])\n  .limit(1)'),
    'db.getCollection("a").aggregate([])\n  .limit(1).explain("executionStats")',
  );
  assert.equal(
    mongoExplain("db.users.countDocuments({})"),
    'db.users.countDocuments({}).explain("executionStats")',
  );
  assert.equal(
    mongoExplain('{"find": "users", "filter": {}}'),
    '{"explain": {"find": "users", "filter": {}}, "verbosity": "executionStats"}',
  );
  assert.equal(
    mongoExplain("{ aggregate: 'users', pipeline: [] }"),
    '{"explain": { aggregate: \'users\', pipeline: [] }, "verbosity": "executionStats"}',
  );
  // Already an explanation: as it is.
  assert.equal(
    mongoExplain("db.users.find().explain()"),
    "db.users.find().explain()",
  );
  assert.equal(
    mongoExplain('{"explain": {"find": "u"}}'),
    '{"explain": {"find": "u"}}',
  );
  // Not explainable.
  assert.equal(mongoExplain("db.users.insertOne({ a: 1 })"), null);
  assert.equal(mongoExplain('{"insert": "users", "documents": []}'), null);
  assert.equal(mongoExplain("show dbs"), null);
  assert.equal(mongoExplain("use shop"), null);
});
