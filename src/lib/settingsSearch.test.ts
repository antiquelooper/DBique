import assert from "node:assert/strict";
import { test } from "node:test";
import { matchesAll, queryWords, wordsRegex } from "./settingsSearch.ts";

test("a query is its lower-cased words; blank is none", () => {
  assert.deepEqual(queryWords("  Font   SIZE "), ["font", "size"]);
  assert.deepEqual(queryWords(" \t "), []);
});

test("every word must appear, in any of the texts, ignoring case", () => {
  const row = ["Font", "Query editor", undefined, "Ctrl+Enter"];
  assert.ok(matchesAll(queryWords("font editor"), row));
  assert.ok(matchesAll(queryWords("ctrl+enter"), row));
  assert.ok(!matchesAll(queryWords("font sidebar"), row));
  assert.ok(matchesAll([], row));
  assert.ok(matchesAll(queryWords("글꼴"), ["글꼴", "쿼리 에디터"]));
});

test("a word does not match across two texts", () => {
  assert.ok(!matchesAll(["ab"], ["a", "b"]));
});

test("the highlight puts every hit at an odd index, the longer word whole", () => {
  const re = wordsRegex(queryWords("font fonts"));
  assert.ok(re);
  assert.deepEqual("Reset all Fonts and the font".split(re), [
    "Reset all ",
    "Fonts",
    " and the ",
    "font",
    "",
  ]);
  assert.deepEqual("Ctrl+Shift+T".split(wordsRegex(["+shift+"]) ?? ""), [
    "Ctrl",
    "+Shift+",
    "T",
  ]);
  assert.equal(wordsRegex([]), null);
});
