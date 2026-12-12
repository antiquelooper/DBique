import assert from "node:assert/strict";
import { test } from "node:test";
import { dependsOnSession } from "./session.ts";

test("a later statement that reads a user variable depends on the session", () => {
  assert.equal(
    dependsOnSession(
      ["SET @d = '2024-01-01'", "SELECT * FROM t WHERE x >= @d"],
      1,
    ),
    true,
  );
  assert.equal(dependsOnSession(["SET @`d` = 1", "SELECT @`d`"], 1), true);
});

test("the first statement and plain reads do not", () => {
  assert.equal(dependsOnSession(["SELECT @x := 1"], 0), false);
  assert.equal(dependsOnSession(["SELECT 1", "SELECT * FROM t"], 1), false);
});

test("system variables, quoted @, comments and user@host are not user variables", () => {
  const read = (sql: string) => dependsOnSession(["SELECT 1", sql], 1);
  assert.equal(read("SELECT @@sql_mode, @@session.autocommit"), false);
  assert.equal(read("SELECT * FROM u WHERE mail LIKE '%@gmail.com'"), false);
  assert.equal(read('SELECT "a@b" -- @x\n'), false);
  assert.equal(read("SELECT /* @x */ 1"), false);
  assert.equal(read("SHOW GRANTS FOR 'root'@'localhost'"), false);
  assert.equal(read("SHOW GRANTS FOR root@localhost"), false);
});

test("a temporary table or a prepared statement earlier in the script", () => {
  assert.equal(
    dependsOnSession(
      ["create temporary table tmp as select 1", "select * from tmp"],
      1,
    ),
    true,
  );
  assert.equal(
    dependsOnSession(["PREPARE s FROM 'select 1'", "EXECUTE s"], 1),
    true,
  );
  assert.equal(
    dependsOnSession(["-- note\nCREATE TABLE t (a int)", "select * from t"], 1),
    false,
  );
});
