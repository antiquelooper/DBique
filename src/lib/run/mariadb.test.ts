import assert from "node:assert/strict";
import { test } from "node:test";
import { analyze } from "./mariadb.ts";

test("only statements that read are analyzed, since ANALYZE runs them", () => {
  assert.equal(analyze(" select 1 ; "), "ANALYZE select 1");
  assert.equal(analyze("(SELECT 1)"), "ANALYZE (SELECT 1)");
  assert.equal(
    analyze("WITH c AS (SELECT 1) SELECT * FROM c"),
    "ANALYZE WITH c AS (SELECT 1) SELECT * FROM c",
  );
  assert.equal(
    analyze("analyze format=json select 1"),
    "analyze format=json select 1",
  );
  for (const sql of [
    "UPDATE t SET a = 1",
    "DELETE FROM t",
    "INSERT INTO t VALUES (1)",
    "WITH c AS (SELECT 1) DELETE FROM t",
    "SHOW TABLES",
  ]) {
    assert.equal(analyze(sql), null, sql);
  }
});
