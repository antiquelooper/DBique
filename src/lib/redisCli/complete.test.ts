import assert from "node:assert/strict";
import { test } from "node:test";
import type { CommandDoc } from "../types.ts";
import {
  CHOICES,
  COMMANDS,
  commonPrefix,
  inCase,
  prefixPattern,
  suggestAt,
  type Target,
  targetAt,
} from "./complete.ts";

/** The place and kind, without the candidates. */
const place = (target: Target | null) => {
  if (!target) return null;
  const { items: _, ...rest } = target;
  return rest;
};
const at = (text: string, caret = text.length) => place(targetAt(text, caret));

const doc = (
  name: string,
  key = false,
  options = "",
  subcommands: CommandDoc[] = [],
): CommandDoc => ({
  name,
  key,
  options: options.split(" ").filter(Boolean),
  subcommands,
});
const DOCS = [
  doc("CLEAR"),
  doc("CONFIG", false, "", [
    doc("GET"),
    doc("HELP"),
    doc("RESETSTAT"),
    doc("REWRITE"),
    doc("SET"),
  ]),
  doc("GET", true),
  doc("GETDEL", true),
  doc("JSON.GET"),
  doc("OBJECT", false, "", [doc("ENCODING", true), doc("HELP")]),
  doc("SET", true, "NX XX GET EX PX EXAT PXAT KEEPTTL"),
  doc("VADD", true, "REDUCE NOQUANT"),
  doc("XGROUP", false, "", [doc("CREATE", true, "MKSTREAM ENTRIESREAD")]),
];
/** What Tab completes at the end of `text`: its kind and candidates. */
const tab = (text: string) => {
  const target = targetAt(text, text.length, DOCS);
  return target && [target.kind, ...target.items];
};
/** What typing `text` lists. */
const typing = (text: string, caret = text.length) =>
  suggestAt(text, caret, DOCS)?.items ?? null;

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
  assert.deepEqual(at(text, 8), {
    start: 6,
    end: 9,
    prefix: "SE",
    kind: "command",
  });
  assert.deepEqual(at(text, 12), {
    start: 10,
    end: 12,
    prefix: "us",
    kind: "key",
  });
  assert.deepEqual(at("\nGE", 3), {
    start: 1,
    end: 3,
    prefix: "GE",
    kind: "command",
  });
});

test("without the server's list, the core commands", () => {
  const names = (text: string) => targetAt(text, text.length)?.items;
  assert.deepEqual(names("hge"), ["HGET", "HGETALL"]);
  assert.deepEqual(names("zrangeby"), ["ZRANGEBYLEX", "ZRANGEBYSCORE"]);
  assert.equal(names("")?.length, CHOICES, "capped");
  assert.deepEqual(names("nosuch"), []);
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

test("the server's commands, subcommands and options", () => {
  assert.deepEqual(tab("va"), ["command", "VADD"]);
  assert.deepEqual(tab("hge"), ["command"], "not in the list of this server");
  assert.deepEqual(tab("config re"), ["subcommand", "RESETSTAT", "REWRITE"]);
  assert.equal(tab("config ")?.length, 6, "every subcommand");
  assert.equal(tab('config "g'), null);
  assert.equal(tab("config get max"), null);
  assert.equal(tab("config nosuch x"), null);
  assert.deepEqual(tab("set k v e"), ["option", "EX", "EXAT"]);
  assert.deepEqual(tab("xgroup create k g 0 m"), ["option", "MKSTREAM"]);
});

test("options stay out of the way of values", () => {
  assert.equal(tab("set k v "), null, "nothing typed yet");
  assert.equal(tab('set k "n'), null, "quoted");
  assert.equal(tab("set k hello"), null, "no option starts with it");
  assert.deepEqual(tab("set k v ex 10 e"), ["option", "EXAT"], "used once");
  assert.equal(tab("set k v nx n"), null, "already in the line");
  // The word at the caret is not its own earlier use.
  assert.deepEqual(tab("set k v nx"), ["option", "NX"]);
});

test("a key goes where the server says, or where it is known to", () => {
  assert.deepEqual(tab("vadd "), ["key"]);
  assert.deepEqual(tab("object encoding us"), ["key"]);
  assert.equal(tab("object help us"), null);
  assert.deepEqual(tab("json.get us"), ["key"], "a module without arguments");
});

test("typing lists names, never keys", () => {
  assert.deepEqual(typing("ge"), ["GET", "GETDEL"]);
  assert.deepEqual(typing("get"), ["GET", "GETDEL"]);
  assert.deepEqual(typing("set k v ex"), ["EX", "EXAT"]);
  assert.equal(typing("config ")?.length, 5);
  assert.equal(typing("get us"), null, "a key costs a SCAN");
  assert.equal(typing("getdel"), null, "complete");
  assert.equal(typing("config get"), null, "complete");
  assert.equal(typing("nosuch"), null);
  assert.equal(typing(""), null);
  assert.equal(typing("get a\n"), null, "a new line");
  assert.deepEqual(typing("ge k", 2), ["GET", "GETDEL"], "inside the line");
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
