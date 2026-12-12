// Run with `pnpm test` (Node's built-in runner; no test dependency).
import assert from "node:assert/strict";
import { test } from "node:test";
import {
  delimiterAt,
  postgresStatementAt,
  splitPostgres,
  splitSql,
  splitSqlite,
  sqliteStatementAt,
  statementAt,
  usedDb,
} from "./split.ts";

const texts = (sql: string) =>
  splitSql(sql).map((r) => sql.slice(r.start, r.end));

test("splits on semicolons and drops blank statements", () => {
  assert.deepEqual(texts("SELECT 1; SELECT 2;"), ["SELECT 1", "SELECT 2"]);
  assert.deepEqual(texts("SELECT 1;;\n ; SELECT 2"), ["SELECT 1", "SELECT 2"]);
  assert.deepEqual(texts("  \n "), []);
  assert.deepEqual(texts(""), []);
});

test("semicolons inside quotes do not split", () => {
  assert.deepEqual(texts("SELECT 'a;b'; SELECT \"c;d\"; SELECT `e;f`"), [
    "SELECT 'a;b'",
    'SELECT "c;d"',
    "SELECT `e;f`",
  ]);
  // A backslash escape and a doubled quote both keep the string open.
  assert.deepEqual(texts("SELECT 'it\\';s'; SELECT 'it'';s'; SELECT 3"), [
    "SELECT 'it\\';s'",
    "SELECT 'it'';s'",
    "SELECT 3",
  ]);
  // Backticks have no backslash escape: the backslash is a name character.
  assert.deepEqual(texts("SELECT `a\\`; SELECT 2"), [
    "SELECT `a\\`",
    "SELECT 2",
  ]);
  // An unterminated string runs to the end.
  assert.deepEqual(texts("SELECT 'a; SELECT 2"), ["SELECT 'a; SELECT 2"]);
});

test("comments are not code", () => {
  const sql =
    "-- first\nSELECT 1 -- one; two\n; # hash; comment\n/* block; */ SELECT /* in; */ 2;\n-- tail";
  assert.deepEqual(texts(sql), ["SELECT 1", "SELECT /* in; */ 2"]);
  // `--` needs whitespace after it; `--5` is a minus sign twice.
  assert.deepEqual(texts("SELECT 1--5; SELECT 2"), ["SELECT 1--5", "SELECT 2"]);
  // ASCII whitespace or control characters count, a Unicode space does not.
  assert.deepEqual(texts("SELECT 1 --\u00a0x; SELECT 2"), [
    "SELECT 1 --\u00a0x",
    "SELECT 2",
  ]);
  assert.deepEqual(texts("SELECT 1 --\u0001 x; y\n; SELECT 2"), [
    "SELECT 1",
    "SELECT 2",
  ]);
  assert.deepEqual(texts("SELECT 1 --\u007f x; y\n; SELECT 2"), [
    "SELECT 1",
    "SELECT 2",
  ]);
  // A comment alone is no statement.
  assert.deepEqual(texts("-- nothing\n/* here */"), []);
  // The executable forms are code.
  assert.deepEqual(texts("/*!40101 SET x = 1 */; /*+ hint */ SELECT 1"), [
    "/*!40101 SET x = 1 */",
    "/*+ hint */ SELECT 1",
  ]);
});

test("DELIMITER changes where statements end", () => {
  const sql = [
    "SELECT 0;",
    "DELIMITER $$",
    "CREATE PROCEDURE p() BEGIN",
    "  SELECT 1;",
    "  SELECT 2;",
    "END$$",
    "delimiter ;",
    "SELECT 3;",
  ].join("\n");
  assert.deepEqual(texts(sql), [
    "SELECT 0",
    "CREATE PROCEDURE p() BEGIN\n  SELECT 1;\n  SELECT 2;\nEND",
    "SELECT 3",
  ]);
  // The DELIMITER line is a command, not a statement, and `;` is code again after `//`.
  assert.deepEqual(texts("DELIMITER //\nSELECT 1; SELECT 2//\nSELECT 3"), [
    "SELECT 1; SELECT 2",
    "SELECT 3",
  ]);
});

test("offsets are UTF-16 indexes", () => {
  const sql = "SELECT '😀한글'; SELECT 2";
  const [a, b] = splitSql(sql);
  assert.equal(sql.slice(a.start, a.end), "SELECT '😀한글'");
  assert.equal(sql.slice(b.start, b.end), "SELECT 2");
  assert.equal(a.end, "SELECT '😀한글'".length);
});

test("the caret belongs to the last statement starting at or before it", () => {
  const sql = "SELECT 1;\n\n-- two\nSELECT 2;\n";
  const at = (offset: number) => {
    const r = statementAt(sql, offset);
    return r && sql.slice(r.start, r.end);
  };
  assert.equal(at(0), "SELECT 1");
  assert.equal(at(4), "SELECT 1");
  // Right after the semicolon, in the blank lines, in the comment above the next one.
  assert.equal(at(9), "SELECT 1");
  assert.equal(at(10), "SELECT 1");
  assert.equal(at(sql.indexOf("-- two") + 3), "SELECT 1");
  // Its own first character and everything after it.
  assert.equal(at(sql.indexOf("SELECT 2")), "SELECT 2");
  assert.equal(at(sql.indexOf("SELECT 2") + 4), "SELECT 2");
  // After the last semicolon, and at the very end.
  assert.equal(at(sql.length - 1), "SELECT 2");
  assert.equal(at(sql.length), "SELECT 2");
  // Before the first statement the first one is meant.
  assert.equal(statementAt("-- lead\nSELECT 1", 2) && "SELECT 1", "SELECT 1");
  assert.equal(statementAt("  ", 1), null);
  assert.equal(statementAt("", 0), null);
});

test("a caret between statements that touch picks the next one", () => {
  const sql = "SELECT 1;SELECT 2";
  const r = statementAt(sql, 9);
  assert.equal(r && sql.slice(r.start, r.end), "SELECT 2");
  const before = statementAt(sql, 8);
  assert.equal(before && sql.slice(before.start, before.end), "SELECT 1");
});

test("USE names the database, plain or in backticks", () => {
  assert.equal(usedDb("use sys"), "sys");
  assert.equal(usedDb("USE\n  shop_v2"), "shop_v2");
  assert.equal(usedDb("use `my db`"), "my db");
  assert.equal(usedDb("use `a``b`"), "a`b");
  assert.equal(usedDb("select 1"), null);
  assert.equal(usedDb("user_list"), null);
  assert.equal(usedDb("use"), null);
});

const sqlite = (sql: string) =>
  splitSqlite(sql).map((r) => sql.slice(r.start, r.end));

test("SQLite: quotes, brackets and comments keep their semicolons", () => {
  assert.deepEqual(
    sqlite("SELECT 'a;b'; SELECT \"c;d\"; SELECT `e;f`; SELECT [g;h]"),
    ["SELECT 'a;b'", 'SELECT "c;d"', "SELECT `e;f`", "SELECT [g;h]"],
  );
  // A doubled quote stays inside; a backslash is an ordinary character.
  assert.deepEqual(sqlite("SELECT 'it'';s'; SELECT 'a\\'; SELECT 2"), [
    "SELECT 'it'';s'",
    "SELECT 'a\\'",
    "SELECT 2",
  ]);
  // `--` needs no space after it, and `#` is no comment.
  assert.deepEqual(sqlite("SELECT 1--5; x\n; SELECT /* ; */ 2 # 3; SELECT 4"), [
    "SELECT 1",
    "SELECT /* ; */ 2 # 3",
    "SELECT 4",
  ]);
  // No DELIMITER: the line is a statement of its own up to the first `;`.
  assert.deepEqual(sqlite("DELIMITER //\nSELECT 1; SELECT 2//"), [
    "DELIMITER //\nSELECT 1",
    "SELECT 2//",
  ]);
});

test("SQLite: a trigger body is one statement, CASE … END inside it too", () => {
  const trigger = [
    "CREATE TRIGGER t AFTER INSERT ON a BEGIN",
    "  INSERT INTO log VALUES (new.id);",
    "  UPDATE b SET n = CASE WHEN n > 0 THEN n END;",
    "END",
  ].join("\n");
  assert.deepEqual(sqlite(`SELECT 0;\n${trigger};\nSELECT 1;`), [
    "SELECT 0",
    trigger,
    "SELECT 1",
  ]);
  const temp =
    "create temporary trigger if not exists [x;y] before delete on a begin select 1; end";
  assert.deepEqual(sqlite(`${temp}; select 2`), [temp, "select 2"]);
  assert.deepEqual(
    sqlite(
      "EXPLAIN QUERY PLAN CREATE TEMP TRIGGER t AFTER UPDATE ON a BEGIN DELETE FROM b; END; SELECT 3",
    ),
    [
      "EXPLAIN QUERY PLAN CREATE TEMP TRIGGER t AFTER UPDATE ON a BEGIN DELETE FROM b; END",
      "SELECT 3",
    ],
  );
  // Outside CREATE TRIGGER, BEGIN and END are transaction statements.
  assert.deepEqual(sqlite("BEGIN; INSERT INTO a VALUES (1); END;"), [
    "BEGIN",
    "INSERT INTO a VALUES (1)",
    "END",
  ]);
  assert.deepEqual(sqlite("CREATE TABLE trigger_log (x); SELECT 4"), [
    "CREATE TABLE trigger_log (x)",
    "SELECT 4",
  ]);
  // An unfinished trigger runs to the end of the text.
  assert.deepEqual(sqlite("CREATE TRIGGER t BEGIN SELECT 1; SELECT 2"), [
    "CREATE TRIGGER t BEGIN SELECT 1; SELECT 2",
  ]);
});

test("SQLite: the caret's statement", () => {
  const sql = "SELECT 1;\n-- two\nSELECT [a;b];";
  const at = (offset: number) => {
    const r = sqliteStatementAt(sql, offset);
    return r && sql.slice(r.start, r.end);
  };
  assert.equal(at(sql.indexOf("-- two") + 2), "SELECT 1");
  assert.equal(at(sql.indexOf("a;b")), "SELECT [a;b]");
  assert.equal(sqliteStatementAt("-- only", 3), null);
});

const pg = (sql: string) =>
  splitPostgres(sql).map((r) => sql.slice(r.start, r.end));

test("PostgreSQL: quotes, E-strings and comments keep their semicolons", () => {
  assert.deepEqual(pg("SELECT 'a;b'; SELECT \"c;d\"; SELECT 'it'';s'"), [
    "SELECT 'a;b'",
    'SELECT "c;d"',
    "SELECT 'it'';s'",
  ]);
  // A backslash is an ordinary character in '…'; E'…' takes escapes, so `\'` stays inside.
  assert.deepEqual(
    pg("SELECT 'a\\'; SELECT E'b\\';c'; SELECT e'\\\\'; SELECT 2"),
    ["SELECT 'a\\'", "SELECT E'b\\';c'", "SELECT e'\\\\'", "SELECT 2"],
  );
  // `--` needs no space after it, `#` is no comment, block comments nest.
  assert.deepEqual(
    pg("SELECT 1--5; x\n; SELECT /* a /* ; */ ; */ 2 # 3; SELECT 4"),
    ["SELECT 1", "SELECT /* a /* ; */ ; */ 2 # 3", "SELECT 4"],
  );
});

test("PostgreSQL: dollar quotes, with or without a tag", () => {
  const fn = [
    "CREATE FUNCTION f() RETURNS int AS $body$",
    "BEGIN",
    "  RAISE NOTICE $$a;b$$;",
    "  RETURN 1;",
    "END;",
    "$body$ LANGUAGE plpgsql",
  ].join("\n");
  assert.deepEqual(pg(`${fn};\nSELECT 1;`), [fn, "SELECT 1"]);
  assert.deepEqual(pg("DO $$ BEGIN PERFORM 1; END $$; SELECT 2"), [
    "DO $$ BEGIN PERFORM 1; END $$",
    "SELECT 2",
  ]);
  // `$1` is a parameter and `a$b` a name, not dollar quotes.
  assert.deepEqual(pg("SELECT $1, a$b$; SELECT 3"), [
    "SELECT $1, a$b$",
    "SELECT 3",
  ]);
  // An unclosed quote runs to the end of the text.
  assert.deepEqual(pg("SELECT $x$ ; SELECT 4"), ["SELECT $x$ ; SELECT 4"]);
});

test("PostgreSQL: a BEGIN ATOMIC body is one statement, CASE … END inside it too", () => {
  const fn = [
    "CREATE OR REPLACE FUNCTION f(a int) RETURNS int LANGUAGE sql",
    "BEGIN ATOMIC",
    "  INSERT INTO log VALUES (a);",
    "  SELECT CASE WHEN a > 0 THEN a END;",
    "END",
  ].join("\n");
  assert.deepEqual(pg(`SELECT 0;\n${fn};\nSELECT 1;`), [
    "SELECT 0",
    fn,
    "SELECT 1",
  ]);
  const proc = "create procedure p() begin atomic delete from t; end";
  assert.deepEqual(pg(`${proc}; select 2`), [proc, "select 2"]);
  // Outside a routine, BEGIN and END are transaction statements.
  assert.deepEqual(pg("BEGIN; INSERT INTO a VALUES (1); END;"), [
    "BEGIN",
    "INSERT INTO a VALUES (1)",
    "END",
  ]);
  // An unfinished body runs to the end of the text.
  assert.deepEqual(pg("CREATE FUNCTION f() BEGIN ATOMIC SELECT 1; SELECT 2"), [
    "CREATE FUNCTION f() BEGIN ATOMIC SELECT 1; SELECT 2",
  ]);
  // A parameter named `begin` is a name, not a body.
  const overlap =
    "CREATE FUNCTION overlap(begin date, finish date) RETURNS bool AS $$ SELECT begin < finish $$ LANGUAGE sql";
  assert.deepEqual(pg(`${overlap}; SELECT 1; DELETE FROM t;`), [
    overlap,
    "SELECT 1",
    "DELETE FROM t",
  ]);
});

test("a selection splits with the DELIMITER in force where it starts", () => {
  const text =
    "SELECT 0;\nDELIMITER $$\ncreate procedure p() begin select 1; select 2; end$$\nDELIMITER ;\nSELECT 3;";
  const from = text.indexOf("create");
  const selected = text.slice(from, text.indexOf("\nDELIMITER ;"));
  assert.equal(delimiterAt(text, from), "$$");
  assert.deepEqual(
    splitSql(selected, delimiterAt(text, from)).map((r) =>
      selected.slice(r.start, r.end),
    ),
    ["create procedure p() begin select 1; select 2; end"],
  );
  // Before the DELIMITER line, and after the one that restores `;`.
  assert.equal(delimiterAt(text, 3), ";");
  assert.equal(delimiterAt(text, text.indexOf("SELECT 3")), ";");
  // A DELIMITER line inside a comment sets nothing.
  assert.equal(delimiterAt("/*\nDELIMITER $$\n*/ SELECT 1", 25), ";");
});

test("PostgreSQL: a ; inside parentheses does not split", () => {
  const rule =
    "CREATE RULE r AS ON INSERT TO a DO ALSO (INSERT INTO b VALUES (1); INSERT INTO c VALUES (2))";
  assert.deepEqual(pg(`${rule}; SELECT 3`), [rule, "SELECT 3"]);
  // A stray `)` closes nothing.
  assert.deepEqual(pg("SELECT 1); SELECT 2"), ["SELECT 1)", "SELECT 2"]);
});

test("PostgreSQL: a psql meta-command is its own line; the caret's statement", () => {
  assert.deepEqual(pg("\\dt  \nSELECT 1;\n\\c shop\nSELECT 2"), [
    "\\dt",
    "SELECT 1",
    "\\c shop",
    "SELECT 2",
  ]);
  const sql = "SELECT 1;\n-- two\nSELECT $$a;b$$;";
  const at = (offset: number) => {
    const r = postgresStatementAt(sql, offset);
    return r && sql.slice(r.start, r.end);
  };
  assert.equal(at(sql.indexOf("-- two") + 2), "SELECT 1");
  assert.equal(at(sql.indexOf("a;b")), "SELECT $$a;b$$");
  assert.equal(postgresStatementAt("/* only */", 3), null);
});
