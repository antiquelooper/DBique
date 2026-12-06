// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import {
  joinType,
  joinValues,
  pickType,
  showsArgs,
  splitType,
  splitValues,
} from "./columnType.ts";

test("a column type splits into the listed name and its arguments, and joins back", () => {
  for (const [type, name, args] of [
    ["varchar(255)", "varchar", "255"],
    ["int unsigned", "int unsigned", ""],
    ["decimal(10,2) unsigned zerofill", "decimal unsigned zerofill", "10,2"],
    ["enum('x)','y z')", "enum", "'x)','y z'"],
    ["tinyint(1)", "tinyint", "1"],
    ["json", "json", ""],
  ]) {
    assert.deepEqual(splitType(type), { name, args });
    assert.equal(joinType({ name, args }), type);
  }
});

test("picking a type that needs a length starts with one", () => {
  assert.equal(pickType("varchar"), "varchar(255)");
  assert.equal(pickType("int unsigned"), "int unsigned");
  assert.equal(pickType("decimal"), "decimal(10,2)");
});

test("the arguments box shows for types that take arguments or already have some", () => {
  assert.equal(showsArgs(splitType("varchar(20)")), true);
  assert.equal(showsArgs(splitType("datetime")), true);
  assert.equal(showsArgs(splitType("tinyint(1)")), true);
  assert.equal(showsArgs(splitType("int")), false);
  assert.equal(showsArgs(splitType("json")), false);
});

test("enum values read from and write back to their quoted list", () => {
  assert.deepEqual(splitValues("'pending','paid','it''s','a,b'"), [
    "pending",
    "paid",
    "it's",
    "a,b",
  ]);
  assert.equal(
    joinValues(["pending", "", "it's", "a,b", " "]),
    "'pending','it''s','a,b'",
  );
  assert.deepEqual(splitValues(joinValues(["x", "y z"])), ["x", "y z"]);
});
