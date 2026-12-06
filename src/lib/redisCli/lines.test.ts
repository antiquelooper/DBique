import assert from "node:assert/strict";
import { test } from "node:test";
import { commandsOf, lineAt, splitLines } from "./lines.ts";

test("one command per line, blank lines skipped", () => {
  assert.deepEqual(commandsOf("GET a\n\n  SET b 1  \r\n\t\nPING"), [
    "GET a",
    "SET b 1",
    "PING",
  ]);
  assert.deepEqual(commandsOf(""), []);
  assert.deepEqual(commandsOf(" \n \n"), []);
  assert.deepEqual(commandsOf("PING\n"), ["PING"]);
});

test("a newline inside quotes belongs to the string", () => {
  assert.deepEqual(commandsOf('SET a "line1\nline2"\nGET a'), [
    'SET a "line1\nline2"',
    "GET a",
  ]);
  assert.deepEqual(commandsOf("SET a 'x\ny'\nGET a"), [
    "SET a 'x\ny'",
    "GET a",
  ]);
  // A backslash escapes a quote: the string goes on.
  assert.deepEqual(commandsOf('SET a "q\\"\nstill"\nGET a'), [
    'SET a "q\\"\nstill"',
    "GET a",
  ]);
  // In single quotes only \' escapes.
  assert.deepEqual(commandsOf("SET a 'it\\'s\nok'\nGET a"), [
    "SET a 'it\\'s\nok'",
    "GET a",
  ]);
  // A lone backslash in single quotes is a character: the quote is still open.
  assert.deepEqual(commandsOf("SET a 'back\\\nGET a"), [
    "SET a 'back\\\nGET a",
  ]);
  // An unterminated quote runs to the end.
  assert.deepEqual(commandsOf('SET a "open\nGET a'), ['SET a "open\nGET a']);
});

test("ranges exclude the blanks around a command", () => {
  const text = "  GET a  \n\nSET b 1";
  const ranges = splitLines(text);
  assert.deepEqual(
    ranges.map((r) => text.slice(r.start, r.end)),
    ["GET a", "SET b 1"],
  );
  assert.equal(ranges[0].start, 2);
});

test("the caret belongs to the command at or before it", () => {
  const text = "GET a\n\nSET b 1\nPING";
  const at = (offset: number) => {
    const r = lineAt(text, offset);
    return r && text.slice(r.start, r.end);
  };
  assert.equal(at(0), "GET a");
  assert.equal(at(5), "GET a");
  assert.equal(at(6), "GET a", "on the blank line: the one before");
  assert.equal(at(7), "SET b 1");
  assert.equal(at(text.length), "PING");
  assert.equal(lineAt("", 0), null);
  assert.equal(lineAt("\n\n", 1), null);
  // Before the first command: the first.
  assert.equal(
    ((r) => r && "\n\nGET a".slice(r.start, r.end))(lineAt("\n\nGET a", 0)),
    "GET a",
  );
});
