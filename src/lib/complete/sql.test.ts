// Run with `pnpm test`. A `|` in a sample marks the caret.
import assert from "node:assert/strict";
import { test } from "node:test";
import { changesSchema } from "./ddl.ts";
import { pgTableFor, pgTables, type SqlContext, sqlContext } from "./sql.ts";

const ctx = (sample: string): SqlContext => {
  const [before, after = ""] = sample.split("|");
  return sqlContext(before + after, before.length);
};

/** The fields of `expected` that `actual` has, so tests need not spell out offsets. */
const has = (sample: string, expected: Record<string, unknown>) => {
  const actual = ctx(sample) as unknown as Record<string, unknown>;
  for (const [key, value] of Object.entries(expected)) {
    assert.deepEqual(actual[key], value, `${sample}: ${key}`);
  }
};

const users = { table: "users" };

test("a table is expected after FROM, JOIN, UPDATE, INTO and TABLE", () => {
  for (const sample of [
    "SELECT * FROM |",
    "SELECT * FROM users u JOIN |",
    "SELECT * FROM users u LEFT OUTER JOIN |",
    "UPDATE |",
    "UPDATE LOW_PRIORITY |",
    "INSERT INTO |",
    "DELETE FROM |",
    "TRUNCATE TABLE |",
    "ALTER TABLE |",
    "DESCRIBE |",
    "DESC |",
    "SELECT * FROM users,\n  |",
  ]) {
    has(sample, { kind: "table", db: undefined });
  }
});

test("a table can follow a comma only in a FROM list", () => {
  has("SELECT * FROM users, |", { kind: "table" });
  has("UPDATE users, |", { kind: "table" });
  has("SELECT a, | FROM users", { kind: "expr" });
});

test("db. in a table position names the database", () => {
  has("SELECT * FROM shop.|", { kind: "table", db: "shop" });
  has("SELECT * FROM a, shop.us|", { kind: "table", db: "shop" });
  has("SELECT * FROM `my db`.|", { kind: "table", db: "my db" });
  // Three parts is no table.
  has("SELECT * FROM a.b.|", { kind: "none" });
});

test("the word under the caret is what a suggestion replaces", () => {
  const sample = "SELECT * FROM us|ers WHERE 1";
  const text = sample.replace("|", "");
  const at = ctx(sample);
  assert.equal(at.kind, "table");
  assert.equal(
    text.slice((at as { from: number }).from, (at as { to: number }).to),
    "users",
  );
  const tick = ctx("SELECT * FROM `us|");
  assert.equal(tick.kind, "table");
  assert.equal((tick as { tick: boolean }).tick, true);
});

test("a name that is only being created gets no table suggestions", () => {
  has("CREATE TABLE |", { kind: "none" });
  has("CREATE TABLE users (|", { kind: "none" });
});

test("USE completes database names", () => {
  has("USE |", { kind: "database" });
  has("use sh|", { kind: "database" });
  has("USE shop |", { kind: "none" });
});

test("after a table name only keywords make sense", () => {
  has("SELECT * FROM users |", { kind: "keyword" });
  has("SELECT * FROM users u |", { kind: "keyword" });
  has("SELECT * FROM users u JOIN orders o |", { kind: "keyword" });
  has("SELECT * FROM users FOR UPDATE |", { kind: "none" });
});

test("expressions get the columns of the statement's tables", () => {
  for (const sample of [
    "SELECT | FROM users",
    "SELECT id, | FROM users",
    "SELECT * FROM users WHERE |",
    "SELECT * FROM users WHERE a = 1 AND |",
    "SELECT * FROM users GROUP BY |",
    "SELECT * FROM users ORDER BY name DESC, |",
    "SELECT * FROM users GROUP BY a HAVING |",
    "UPDATE users SET |",
    "UPDATE users SET a = 1, |",
    "SELECT COUNT(|) FROM users",
  ]) {
    has(sample, { kind: "expr", tables: [users] });
  }
});

test("a join condition sees every joined table", () => {
  has("SELECT * FROM users u JOIN orders o ON |", {
    kind: "expr",
    tables: [
      { table: "users", alias: "u" },
      { table: "orders", alias: "o" },
    ],
  });
});

test("aliases come from the statement, with or without AS and a schema", () => {
  has("SELECT u.| FROM users u", {
    kind: "qualified",
    parts: ["u"],
    tables: [{ table: "users", alias: "u" }],
  });
  has("SELECT o.| FROM shop.users AS u, orders AS o", {
    kind: "qualified",
    parts: ["o"],
    tables: [
      { db: "shop", table: "users", alias: "u" },
      { table: "orders", alias: "o" },
    ],
  });
  has("SELECT * FROM users u JOIN orders o ON u.id = o.|", {
    kind: "qualified",
    parts: ["o"],
    tables: [
      { table: "users", alias: "u" },
      { table: "orders", alias: "o" },
    ],
  });
  has("SELECT x.| FROM `my db`.`users` `x`", {
    parts: ["x"],
    tables: [{ db: "my db", table: "users", alias: "x" }],
  });
  // A keyword is not an alias.
  has("SELECT | FROM users WHERE 1 = 1", { tables: [users] });
  has("SELECT | FROM users LEFT JOIN orders ON 1", {
    tables: [users, { table: "orders" }],
  });
  has("SELECT | FROM users u INNER JOIN orders o USING (id)", {
    tables: [
      { table: "users", alias: "u" },
      { table: "orders", alias: "o" },
    ],
  });
});

test("a qualifier may be a table or a schema qualified table", () => {
  has("SELECT users.| FROM users", { kind: "qualified", parts: ["users"] });
  has("SELECT shop.users.| FROM shop.users", {
    kind: "qualified",
    parts: ["shop", "users"],
  });
  has("users.|", { kind: "qualified", parts: ["users"], tables: [] });
});

test("INSERT lists the columns of its table", () => {
  has("INSERT INTO users (|", { kind: "insertColumns", table: users });
  has("INSERT INTO users (id, na|", { kind: "insertColumns", table: users });
  has("INSERT INTO shop.users (id, |", {
    kind: "insertColumns",
    table: { db: "shop", table: "users" },
  });
  // After VALUES the parentheses hold values, not columns.
  has("INSERT INTO users (id) VALUES (|", { kind: "expr", tables: [] });
  has("INSERT INTO users (id) SELECT | FROM orders", {
    kind: "expr",
    tables: [users, { table: "orders" }],
  });
  has("INSERT INTO users (id) VALUES (1) ON DUPLICATE KEY UPDATE |", {
    kind: "expr",
    tables: [users],
  });
});

test("only the statement under the caret counts", () => {
  has("SELECT 1 FROM a; SELECT | FROM b", {
    kind: "expr",
    tables: [{ table: "b" }],
  });
  has("SELECT 1 FROM a;\nSELECT | FROM b; SELECT 2 FROM c", {
    tables: [{ table: "b" }],
  });
  // After a semicolon a new statement starts.
  has("SELECT 1 FROM a; |", { kind: "expr", tables: [] });
  has("|", { kind: "expr", tables: [] });
  has("sel|", { kind: "expr", tables: [] });
});

test("subqueries see the whole statement, derived tables are skipped", () => {
  has("SELECT * FROM users WHERE id IN (SELECT | FROM orders)", {
    kind: "expr",
    tables: [users, { table: "orders" }],
  });
  has("SELECT * FROM (SELECT 1 AS a) x WHERE |", { kind: "expr", tables: [] });
  has("SELECT * FROM (|", { kind: "none" });
});

test("strings and comments get nothing", () => {
  has("SELECT 'from |'", { kind: "none" });
  has('SELECT "a |', { kind: "none" });
  has("SELECT 1 -- FROM |", { kind: "none" });
  has("SELECT 1 # FROM |\n", { kind: "none" });
  has("SELECT /* FROM | */ 1", { kind: "none" });
  has("-- note |\nSELECT 1", { kind: "none" });
  // Right after the string or comment is code again.
  has("SELECT 'a'| FROM users", { kind: "expr" });
  has("SELECT 1 /* x */ |", { kind: "expr" });
  has("SELECT 1 --|", { kind: "none" });
  has("SELECT 1 --x|", { kind: "expr" });
});

test("LIMIT and OFFSET take numbers", () => {
  has("SELECT * FROM users LIMIT |", { kind: "none" });
  has("SELECT * FROM users LIMIT 5 OFFSET |", { kind: "none" });
});

test("DELIMITER blocks split like the editor does", () => {
  has("DELIMITER $$\nSELECT 1 FROM a $$\nSELECT | FROM b $$", {
    kind: "expr",
    tables: [{ table: "b" }],
  });
});

test("DDL statements are told apart for the cache", () => {
  for (const sql of [
    "CREATE TABLE a (id INT)",
    "  alter table a add b int",
    "DROP DATABASE x",
    "-- why\nTRUNCATE a",
    "/* why */ RENAME TABLE a TO b",
  ]) {
    assert.equal(changesSchema("mysql", sql), true, sql);
  }
  for (const sql of [
    "SELECT 'create table'",
    "INSERT INTO a VALUES (1)",
    "SHOW TABLES",
  ]) {
    assert.equal(changesSchema("mysql", sql), false, sql);
  }
  assert.equal(changesSchema("mongodb", '{"drop": "users"}'), true);
  assert.equal(changesSchema("mongodb", '{"create": "users"}'), true);
  assert.equal(changesSchema("mongodb", "db.users.drop()"), true);
  assert.equal(changesSchema("mongodb", 'db.createCollection("x")'), true);
  assert.equal(changesSchema("mongodb", '{"find": "drop"}'), false);
  assert.equal(changesSchema("mongodb", "db.users.find({})"), false);
  assert.equal(changesSchema("redis", "FLUSHDB"), false);
});

test("SQLite quotes names with double quotes and brackets", () => {
  const lite = (sample: string, expected: Record<string, unknown>) => {
    const [before, after = ""] = sample.split("|");
    const actual = sqlContext(
      before + after,
      before.length,
      "sqlite",
    ) as unknown as Record<string, unknown>;
    for (const [key, value] of Object.entries(expected)) {
      assert.deepEqual(actual[key], value, `${sample}: ${key}`);
    }
  };
  lite('SELECT "my t".| FROM "my t"', { kind: "qualified", parts: ["my t"] });
  lite("SELECT * FROM [my t] WHERE |", {
    kind: "expr",
    tables: [{ table: "my t" }],
  });
  lite("SELECT 'it''s |", { kind: "none" });
  // `--` needs no space and `#` is no comment.
  lite("SELECT 1 --x|", { kind: "none" });
  lite("SELECT * FROM a # FROM |", { kind: "table" });
  // A trigger body is part of its CREATE TRIGGER statement.
  lite("CREATE TRIGGER t AFTER INSERT ON a BEGIN DELETE FROM b; UPDATE | ", {
    kind: "table",
  });
  assert.equal(changesSchema("sqlite", "CREATE VIEW v AS SELECT 1"), true);
});

test("PostgreSQL: schema-qualified names, dollar quotes, E-strings and nested comments", () => {
  const pg = (sample: string, expected: Record<string, unknown>) => {
    const [before, after = ""] = sample.split("|");
    const actual = sqlContext(
      before + after,
      before.length,
      "postgres",
    ) as unknown as Record<string, unknown>;
    for (const [key, value] of Object.entries(expected)) {
      assert.deepEqual(actual[key], value, `${sample}: ${key}`);
    }
  };
  // `x.` after FROM names a schema; the provider looks its tables up in the tab's database.
  pg("SELECT * FROM analytics.|", { kind: "table", db: "analytics" });
  pg('SELECT * FROM "My Schema".t WHERE |', {
    kind: "expr",
    tables: [{ db: "My Schema", table: "t" }],
  });
  pg("SELECT s.t.| FROM s.t", { kind: "qualified", parts: ["s", "t"] });
  // A dollar-quoted body, an E-string with `\'` and a nested comment hide what is inside.
  pg("SELECT $$ FROM |", { kind: "none" });
  pg("SELECT $f$ a $f$, * FROM |", { kind: "table" });
  pg("SELECT E'it\\'s', * FROM |", { kind: "table" });
  pg("SELECT /* a /* b */ FROM |", { kind: "none" });
  pg("SELECT /* a /* b */ */ * FROM |", { kind: "table" });
  // A function's BEGIN ATOMIC body is part of its statement.
  pg("CREATE FUNCTION f() BEGIN ATOMIC DELETE FROM a; UPDATE | ", {
    kind: "table",
  });
  assert.equal(changesSchema("postgres", "CREATE SCHEMA s"), true);
});

test("PostgreSQL tables: public by name, others with their schema", () => {
  const tables = [
    { name: "users", schema: "public" },
    { name: "events", schema: "analytics" },
    { name: "users", schema: "audit" },
  ];
  const names = (schema?: string) =>
    pgTables(tables, schema).map((t) => t.names.join("."));
  assert.deepEqual(names(), ["users", "analytics.events", "audit.users"]);
  assert.deepEqual(names("Analytics"), ["events"]);
  assert.deepEqual(names("nope"), []);
  // A bare name is the public table; a qualified one is the schema's.
  assert.equal(pgTableFor(tables, { table: "USERS" })?.schema, "public");
  assert.equal(
    pgTableFor(tables, { db: "audit", table: "users" })?.schema,
    "audit",
  );
  assert.equal(pgTableFor(tables, { table: "events" })?.schema, "analytics");
  assert.equal(pgTableFor(tables, { db: "audit", table: "events" }), undefined);
});

test("PostgreSQL tables: the tab's schema goes first, by name", () => {
  const tables = [
    { name: "users", schema: "public" },
    { name: "orders", schema: "public" },
    { name: "events", schema: "analytics" },
    { name: "users", schema: "audit" },
  ];
  const names = (home?: string) =>
    pgTables(tables, undefined, home).map((t) => t.names.join("."));
  // Its tables by name; a public table it hides needs its schema; the rest as before.
  assert.deepEqual(names("audit"), [
    "public.users",
    "orders",
    "analytics.events",
    "users",
  ]);
  assert.deepEqual(names("Analytics"), [
    "users",
    "orders",
    "events",
    "audit.users",
  ]);
  assert.deepEqual(names("public"), names());
  // After `schema.` it is that schema's tables whatever the tab's.
  assert.deepEqual(
    pgTables(tables, "public", "audit").map((t) => t.names.join(".")),
    ["users", "orders"],
  );
  // A bare name is in the tab's schema first, then in public.
  assert.equal(
    pgTableFor(tables, { table: "users" }, "audit")?.schema,
    "audit",
  );
  assert.equal(
    pgTableFor(tables, { table: "orders" }, "audit")?.schema,
    "public",
  );
  assert.equal(
    pgTableFor(tables, { table: "events" }, "audit")?.schema,
    "analytics",
  );
  assert.equal(
    pgTableFor(tables, { db: "public", table: "users" }, "audit")?.schema,
    "public",
  );
});

test("the rest of the script does not change what a caret asks for", () => {
  const filler = "SELECT 'x;y' FROM a; -- note\n/* c */ DELETE FROM b;\n";
  const shifted = (c: SqlContext, by: number) =>
    JSON.stringify(c, (key, v) =>
      key === "from" || key === "to" ? v - by : v,
    );
  for (const sample of [
    "SELECT | FROM users u",
    "SELECT * FROM users u JOIN |",
    "SELECT u.| FROM users u",
    "SELECT 1; |",
    "SELECT 1 -- note|",
    "-- c|",
    "/* open |",
    "SELECT 'a|",
  ]) {
    const [before, after = ""] = sample.split("|");
    const alone = sqlContext(`${before}${after}\n;`, before.length);
    const inside = sqlContext(
      `${filler}${before}${after}\n;\n${filler}`,
      filler.length + before.length,
    );
    assert.equal(shifted(inside, filler.length), shifted(alone, 0), sample);
  }
  // A DELIMITER line ahead keeps a procedure body one statement.
  has("DELIMITER $$\ncreate procedure p() begin select * from |; end$$", {
    kind: "table",
  });
});

test("RETURNING takes the table's columns", () => {
  for (const sample of [
    "DELETE FROM users RETURNING |",
    "DELETE FROM users WHERE id = 1 RETURNING |",
    "INSERT INTO users (id) VALUES (1) RETURNING |",
  ]) {
    has(sample, { kind: "expr", tables: [{ table: "users" }] });
  }
});
