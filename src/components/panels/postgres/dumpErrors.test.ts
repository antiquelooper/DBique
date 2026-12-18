// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { dumpErrorText } from "./dumpErrors.ts";

const tr = (key: string, params?: Record<string, string>) =>
  `${key}${params ? JSON.stringify(params) : ""}`;

test("a statement a restore stopped at is localized and the server's words stay", () => {
  assert.equal(
    dumpErrorText(
      "Statement 7 failed: ERROR 23505: duplicate key value\nDETAIL: Key (id)=(1) exists.\nINSERT INTO t VALUES (1)",
      tr,
    ),
    'pgdump.stoppedAt{"n":"7","message":"ERROR 23505: duplicate key value\\nDETAIL: Key (id)=(1) exists.\\nINSERT INTO t VALUES (1)"}',
  );
});

test("the notes the backend writes under a failed statement are localized line by line", () => {
  const stopped = dumpErrorText(
    'Statement 2 failed: ERROR 42809: cannot copy to view "v"\nCOPY v (id) FROM stdin\nThe restore stops here: the connection cannot go on after a COPY the server refused to start.',
    tr,
  );
  assert.ok(
    stopped.includes("\\nCOPY v (id) FROM stdin\\npgdump.copyStops"),
    stopped,
  );
  assert.ok(stopped.includes("ERROR 42809: cannot copy to view"), stopped);
});

test("a SQLite restore's failed statement says nothing was changed, localized", () => {
  assert.equal(
    dumpErrorText(
      "Statement 4 failed: UNIQUE constraint failed: t.id\nINSERT INTO t VALUES(1)\nNothing was changed.",
      tr,
    ),
    'pgdump.stoppedAt{"n":"4","message":"UNIQUE constraint failed: t.id\\nINSERT INTO t VALUES(1)\\nsqlitedb.nothingChanged"}',
  );
  assert.equal(
    dumpErrorText("Table orders does not exist; choose the tables again", tr),
    'sqlitedb.tableGone{"name":"orders"}',
  );
});

test("refusals the app words itself are localized with their names", () => {
  assert.equal(
    dumpErrorText('"prod" is a read-only connection: writes are refused', tr),
    'run.readOnlyRefused{"name":"prod"}',
  );
  assert.equal(
    dumpErrorText("Schema Sales does not exist; choose the schemas again", tr),
    'pgdump.schemaGone{"name":"Sales"}',
  );
  assert.equal(
    dumpErrorText("The file is no longer selected; pick it again", tr),
    "pgdump.fileGone",
  );
  assert.equal(
    dumpErrorText(
      "Cannot open C:\\dumps\\a.sql: Access is denied. (os error 5)",
      tr,
    ),
    'pgdump.cannotOpen{"path":"C:\\\\dumps\\\\a.sql","reason":"Access is denied. (os error 5)"}',
  );
  assert.equal(
    dumpErrorText(
      "Cannot write the file: No space left on device (os error 28)",
      tr,
    ),
    'pgdump.cannotWrite{"reason":"No space left on device (os error 28)"}',
  );
});

test("a server error and a cancel stay as they came", () => {
  for (const message of [
    'ERROR 42P01: relation "x" does not exist',
    "Cancelled at statement 3 of the file. What ran before it stays in the database; it and the statements after it did not run.",
    "Cancelled. The file was not written.",
  ]) {
    assert.equal(dumpErrorText(message, tr), message);
  }
});
