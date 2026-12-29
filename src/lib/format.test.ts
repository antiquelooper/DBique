import assert from "node:assert/strict";
import { test } from "node:test";
import { formatMongo, formatSql } from "./format.ts";

const text = (sql: string) => {
  const out = formatSql(sql);
  assert.ok("text" in out, JSON.stringify(out));
  return out.text;
};

test("statements are split by a blank line, keywords upper-cased, indented by 2", () => {
  assert.equal(
    text("select a from t; delete from t where id = 1"),
    "SELECT\n  a\nFROM\n  t;\n\nDELETE FROM t\nWHERE\n  id = 1",
  );
});

test("MariaDB's own clauses format, and DELIMITER lines are left alone", () => {
  const out = formatSql("delete from t where id = 1 returning id", "mariadb");
  assert.deepEqual(out, {
    text: "DELETE FROM t\nWHERE\n  id = 1\nRETURNING\n  id",
  });
  assert.deepEqual(formatSql("DELIMITER $$\nSELECT 1$$", "mariadb"), {
    delimiter: true,
  });
});

test("backtick names, placeholders and strings keep their text", () => {
  const out = text(
    "select `from`, `my table`.`select` from `my table` where s = 'select * from where' and x = ? and y = ?",
  );
  assert.equal(
    out,
    "SELECT\n  `from`,\n  `my table`.`select`\nFROM\n  `my table`\nWHERE\n  s = 'select * from where'\n  AND x = ?\n  AND y = ?",
  );
});

test("operators are upper-case keywords; plain and backtick names keep their case", () => {
  assert.equal(
    text(
      "select `like`, is_null from users where name like 'a%' and email is not null and v regexp '^a' and d > now() - interval 1 day",
    ),
    "SELECT\n  `like`,\n  is_null\nFROM\n  users\nWHERE\n  name LIKE 'a%'\n  AND email IS NOT NULL\n  AND v REGEXP '^a'\n  AND d > now() - INTERVAL 1 day",
  );
});

test("comments stay", () => {
  const out = text("select 1 -- one\n, 2 # two\n/* three */");
  assert.match(out, /-- one/);
  assert.match(out, /# two/);
  assert.match(out, /\/\* three \*\//);
});

test("text it cannot parse is an error with a one-line reason", () => {
  const out = formatSql("select 'unclosed");
  assert.ok("error" in out);
  assert.match(out.error, /Parse error/);
  assert.ok(!out.error.includes("\n"));
});

test("DELIMITER scripts are refused, not broken", () => {
  assert.deepEqual(
    formatSql("DELIMITER //\ncreate procedure p() begin select 1; end//\n"),
    { delimiter: true },
  );
});

test("SQLite: bracket and double-quoted names keep their text, GLOB is a keyword", () => {
  assert.deepEqual(
    formatSql('select [my col], "t".x from "t" where a glob \'x*\'', "sqlite"),
    {
      text: 'SELECT\n  [my col],\n  "t".x\nFROM\n  "t"\nWHERE\n  a GLOB \'x*\'',
    },
  );
});

test("PostgreSQL: casts, ILIKE, jsonb operators and dollar-quoted bodies keep their text", () => {
  assert.deepEqual(
    formatSql(
      "select a::int, b->>'k' from s.\"T\" where n ilike 'x%' limit 5",
      "postgres",
    ),
    {
      text: "SELECT\n  a::int,\n  b ->> 'k'\nFROM\n  s.\"T\"\nWHERE\n  n ILIKE 'x%'\nLIMIT\n  5",
    },
  );
  const body = "$$ select 1; $$";
  const out = formatSql(
    `create function f() returns int as ${body} language sql`,
    "postgres",
  );
  assert.ok("text" in out && out.text.includes(body), JSON.stringify(out));
});

test("Mongo: a find one-liner expands one key per line, strings with braces untouched", () => {
  assert.equal(
    formatMongo(
      'db.users.find({age: {$gt: 30}, name: "a{b}c"}).sort({age: -1}).limit(10)',
    ),
    'db.users.find({\n  age: {\n    $gt: 30\n  },\n  name: "a{b}c"\n}).sort({\n  age: -1\n}).limit(10)',
  );
});

test("Mongo: an aggregate pipeline expands stage by stage", () => {
  assert.equal(
    formatMongo('db.o.aggregate([{$match: {s: "A"}}, {$count: "n"}])'),
    'db.o.aggregate([{\n  $match: {\n    s: "A"\n  }\n}, {\n  $count: "n"\n}])',
  );
});

test("Mongo: statements stay apart, extra blank lines fold to one, shell commands stay", () => {
  assert.equal(
    formatMongo("use shop\ndb.a.find(); db.b.find()\n\n\n\ndb.c.find()"),
    "use shop\ndb.a.find();\ndb.b.find()\n\ndb.c.find()",
  );
});

test("Mongo: a JSON command document stays JSON", () => {
  const out = formatMongo('{"find": "users", "filter": {"age": {"$gt": 1}}}');
  assert.deepEqual(JSON.parse(out), {
    find: "users",
    filter: { age: { $gt: 1 } },
  });
  assert.equal(out.split("\n").length, 8);
});

test("Mongo: half-written text passes through", () => {
  assert.equal(formatMongo("db.users.find({"), "db.users.find({");
});
