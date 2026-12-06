import assert from "node:assert/strict";
import { test } from "node:test";
import {
  COMMANDS,
  commandCandidates,
  commonPrefix,
  inCase,
  prefixPattern,
  targetAt,
} from "./complete.ts";

const at = (text: string, caret = text.length) => targetAt(text, caret);

test("the first word completes as a command", () => {
  assert.deepEqual(at("hg"), {
    start: 0,
    end: 2,
    prefix: "hg",
    kind: "command",
  });
  assert.deepEqual(at(""), { start: 0, end: 0, prefix: "", kind: "command" });
  assert.deepEqual(at("  GE"), {
    start: 2,
    end: 4,
    prefix: "GE",
    kind: "command",
  });
  // The caret inside the word: the word is replaced whole, the prefix is what is before the caret.
  assert.deepEqual(at("GETX k", 3), {
    start: 0,
    end: 4,
    prefix: "GET",
    kind: "command",
  });
  assert.equal(at('"GE'), null, "a quoted command name is not completed");
});

test("the first argument of a key command completes as a key", () => {
  assert.deepEqual(at("GET user:"), {
    start: 4,
    end: 9,
    prefix: "user:",
    kind: "key",
  });
  assert.deepEqual(at("hgetall "), {
    start: 8,
    end: 8,
    prefix: "",
    kind: "key",
  });
  assert.deepEqual(at('GET "my k'), {
    start: 4,
    end: 9,
    prefix: "my k",
    kind: "key",
  });
  assert.equal(at("GET a b"), null, "only the first argument");
  assert.equal(at("CONFIG GET ma"), null, "not a key command");
  assert.equal(at("PING x"), null);
  assert.equal(at("GET a "), null, "a second argument");
});

test("only the line with the caret counts", () => {
  const text = "GET a\nSET us\nPING";
  assert.deepEqual(targetAt(text, 8), {
    start: 6,
    end: 9,
    prefix: "SE",
    kind: "command",
  });
  assert.deepEqual(targetAt(text, 12), {
    start: 10,
    end: 12,
    prefix: "us",
    kind: "key",
  });
  assert.deepEqual(targetAt("\nGE", 3), {
    start: 1,
    end: 3,
    prefix: "GE",
    kind: "command",
  });
});

test("command candidates", () => {
  assert.deepEqual(commandCandidates("hge"), ["HGET", "HGETALL"]);
  assert.deepEqual(commandCandidates("zrangeby"), [
    "ZRANGEBYLEX",
    "ZRANGEBYSCORE",
  ]);
  assert.equal(commandCandidates("").length, 20, "capped");
  assert.equal(commandCandidates("", 5).length, 5);
  assert.deepEqual(commandCandidates("nosuch"), []);
  // What the CLI refuses is not offered.
  for (const refused of [
    "MONITOR",
    "SUBSCRIBE",
    "MULTI",
    "EXEC",
    "BLPOP",
    "HELLO",
  ]) {
    assert.equal(COMMANDS.includes(refused), false, refused);
  }
  assert.equal(new Set(COMMANDS).size, COMMANDS.length, "no duplicates");
  assert.ok(COMMANDS.includes("CLEAR"), "the CLI's own command");
});

test("a lowercase word keeps its case", () => {
  assert.equal(inCase("hg", "HGETALL"), "hgetall");
  assert.equal(inCase("Hg", "HGETALL"), "HGETALL");
  assert.equal(inCase("", "HGETALL"), "HGETALL");
});

test("candidates share a prefix", () => {
  assert.equal(commonPrefix(["user:1", "user:2", "user:10"]), "user:");
  assert.equal(commonPrefix(["abc"]), "abc");
  assert.equal(commonPrefix(["a", "b"]), "");
  assert.equal(commonPrefix([]), "");
});

test("a key prefix becomes a glob that matches only that prefix", () => {
  assert.equal(prefixPattern("user:"), "user:*");
  assert.equal(prefixPattern("a*b?[c]\\"), "a\\*b\\?\\[c\\]\\\\*");
  assert.equal(prefixPattern(""), "*");
});
