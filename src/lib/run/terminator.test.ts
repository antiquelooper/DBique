import assert from "node:assert/strict";
import { test } from "node:test";
import { terminator } from "./index.ts";

test("the delimiter goes right after the last statement, ahead of a trailing comment", () => {
  assert.deepEqual(terminator("mysql", "SELECT 1"), { at: 8, text: ";" });
  assert.deepEqual(terminator("mysql", "SELECT 1 -- note"), {
    at: 8,
    text: ";",
  });
  assert.deepEqual(terminator("postgres", "SELECT 1 # not a comment"), {
    at: 24,
    text: ";",
  });
  assert.deepEqual(terminator("sqlite", "select 1 -- x"), { at: 8, text: ";" });
});

test("an ended statement, or none, needs nothing", () => {
  for (const kind of ["mysql", "postgres", "sqlite"] as const) {
    assert.equal(terminator(kind, "SELECT 1;"), null);
    assert.equal(terminator(kind, "SELECT 1 ;"), null);
    assert.equal(terminator(kind, "SELECT 1; -- done"), null);
    assert.equal(terminator(kind, "SELECT 1 /* c */;"), null);
    assert.equal(terminator(kind, ""), null);
    assert.equal(terminator(kind, "-- only a comment"), null);
  }
});

test("MySQL ends a statement with the DELIMITER in force", () => {
  const body = "DELIMITER $$\ncreate procedure p() begin select 1; end";
  assert.deepEqual(terminator("mysql", body), { at: body.length, text: "$$" });
  assert.equal(terminator("mysql", `${body}$$`), null);
});
