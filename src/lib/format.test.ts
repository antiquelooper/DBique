import assert from "node:assert/strict";
import { test } from "node:test";
import { formatSql } from "./format.ts";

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

test("backtick names, placeholders and strings keep their text", () => {
  const out = text(
    "select `from`, `my table`.`select` from `my table` where s = 'select * from where' and x = ? and y = ?",
  );
  assert.equal(
    out,
    "SELECT\n  `from`,\n  `my table`.`select`\nFROM\n  `my table`\nWHERE\n  s = 'select * from where'\n  AND x = ?\n  AND y = ?",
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
