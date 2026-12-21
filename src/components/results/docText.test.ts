// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { NO_CHANGES, setCell } from "../../lib/editing.ts";
import { effective } from "../editing/mongo.ts";
import { docFindText, docJsonText } from "./docText.ts";

test("Find reads a document as relaxed one-line JSON, lowercased", () => {
  const doc = {
    Name: "Ann",
    n: { $numberLong: "42" },
    big: { $numberLong: "9007199254740993" },
  };
  assert.equal(
    docFindText(doc),
    '{"name":"ann","n":42,"big":{"$numberlong":"9007199254740993"}}',
  );
});

test("the JSON view prints a document indented one level into its array", () => {
  assert.equal(
    docJsonText({ a: { $numberInt: "1" }, b: [true] }),
    '  {\n    "a": 1,\n    "b": [\n      true\n    ]\n  }',
  );
});

test("a document's texts are kept until a pending edit makes it another document", () => {
  const docs = [{ a: "x" }, { a: "y" }];
  const before = docs.map((d) => docFindText(d));
  const p = setCell(NO_CHANGES, 1, "a", "Edited");
  const shown = docs.map((d, row) => effective(d, p, row));
  // The unchanged row is the same object, so its kept text is reused, even after a mutation.
  assert.equal(shown[0], docs[0]);
  docs[0].a = "mutated";
  assert.equal(docFindText(shown[0]), before[0]);
  assert.equal(docFindText(shown[1]), '{"a":"edited"}');
  assert.equal(docJsonText(shown[1]), '  {\n    "a": "Edited"\n  }');
});
