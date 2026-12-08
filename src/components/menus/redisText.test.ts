// Run with `pnpm test` (Node's built-in runner; no test dependency).
import assert from "node:assert/strict";
import { test } from "node:test";
import { readCommand } from "./redisText";

test("read commands quote names the way the CLI reads them back", () => {
  assert.equal(readCommand("string", "user:1"), "GET user:1");
  assert.equal(readCommand("list", 'a "b"\\c'), 'LRANGE "a \\"b\\"\\\\c" 0 -1');
  // A name the tree shows escaped (not UTF-8) is quoted as it is, as the not-found hint does.
  assert.equal(
    readCommand("hash", "\\xac\\xed\\x00\\x05t\\x00\\x04user"),
    'HGETALL "\\xac\\xed\\x00\\x05t\\x00\\x04user"',
  );
  // A UTF-8 name holding `\x` + low hex is an ordinary name: its backslash is escaped.
  assert.equal(readCommand("string", "C:\\x41"), 'GET "C:\\\\x41"');
});
