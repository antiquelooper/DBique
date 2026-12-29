// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { MysqlColumnDef, MysqlTableDef } from "../../../lib/types.ts";
import {
  buildDesired,
  isDirty,
  moveColumn,
  setColumn,
  setPk,
  startEdit,
  toggleDropColumn,
} from "./alter.ts";

const col = (name: string, columnType = "int"): MysqlColumnDef => ({
  name,
  columnType,
  nullable: false,
  default: { kind: "none" },
  autoIncrement: false,
  onUpdate: null,
  invisible: false,
  generated: null,
  comment: "",
  collation: null,
  srid: null,
  check: null,
});

const loaded: MysqlTableDef = {
  columns: [col("id"), col("a"), col("b")],
  primaryKey: ["id"],
  indexes: [
    {
      name: "ab",
      kind: "index",
      columns: [
        { name: "a", prefix: null, desc: false, expression: null },
        { name: "b", prefix: null, desc: false, expression: null },
      ],
      comment: "",
    },
  ],
  options: {
    engine: "InnoDB",
    collation: null,
    comment: "",
    autoIncrement: null,
    convert: false,
  },
};
const uid = (s: ReturnType<typeof startEdit>, name: string) =>
  s.columns.find((c) => c.def.name === name)?.uid ?? -1;

test("an untouched table is not dirty and rebuilds as loaded", () => {
  const s = startEdit(loaded);
  assert.equal(isDirty(s, loaded), false);
  assert.deepEqual(buildDesired(s, loaded), loaded);
});

test("a rename keeps the old name for the diff and follows into the indexes", () => {
  const s = startEdit(loaded);
  const next = setColumn(s, uid(s, "a"), { name: "a2" });
  const desired = buildDesired(next, loaded);
  assert.equal(desired.columns[1].renamedFrom, "a");
  assert.deepEqual(
    desired.indexes[0].columns.map((c) => c.name),
    ["a2", "b"],
  );
  assert.equal(isDirty(next, loaded), true);
});

test("a dropped column leaves its indexes, and an index left empty goes", () => {
  let s = startEdit(loaded);
  s = toggleDropColumn(s, uid(s, "a"));
  assert.deepEqual(
    buildDesired(s, loaded).indexes[0].columns.map((c) => c.name),
    ["b"],
  );
  s = toggleDropColumn(s, uid(s, "b"));
  const desired = buildDesired(s, loaded);
  assert.deepEqual(desired.indexes, []);
  assert.deepEqual(
    desired.columns.map((c) => c.name),
    ["id"],
  );
});

test("a changed primary key follows column order; dropping a key column drops it from the key", () => {
  let s = startEdit(loaded);
  s = setPk(s, uid(s, "b"), true);
  s = setPk(s, uid(s, "a"), true);
  assert.deepEqual(buildDesired(s, loaded).primaryKey, ["id", "a", "b"]);
  s = toggleDropColumn(startEdit(loaded), uid(startEdit(loaded), "id"));
  assert.deepEqual(buildDesired(s, loaded).primaryKey, []);
});

test("moving a column makes the table dirty and moving it back does not", () => {
  const s = startEdit(loaded);
  const moved = moveColumn(s, uid(s, "b"), -1);
  assert.equal(isDirty(moved, loaded), true);
  assert.equal(isDirty(moveColumn(moved, uid(s, "b"), 1), loaded), false);
});
