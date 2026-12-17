// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { SqliteTableDef } from "../../../lib/types.ts";
import {
  buildDesired,
  isDirty,
  setColumn,
  startEdit,
  toggleDropColumn,
} from "../mysql/alter.ts";
import { fromEditable, toEditable } from "./alter.ts";

const loaded: SqliteTableDef = {
  columns: [
    {
      name: "id",
      columnType: "INTEGER",
      nullable: true,
      default: { kind: "none" },
      generated: null,
    },
    {
      name: "qty",
      columnType: "INT",
      nullable: true,
      default: { kind: "expr", value: "1" },
      generated: null,
    },
    {
      name: "twice",
      columnType: "",
      nullable: true,
      default: { kind: "none" },
      generated: { expression: "qty * 2", stored: false },
    },
  ],
  primaryKey: ["id"],
  indexes: [
    {
      name: "big",
      unique: false,
      columns: [{ name: "qty", desc: true }],
      where: "qty > 10",
      sql: "CREATE INDEX big ON t (qty DESC) WHERE qty > 10",
    },
    {
      name: "by_expr",
      unique: true,
      columns: [
        { name: null, desc: false },
        { name: "id", desc: false },
      ],
      where: null,
      sql: "CREATE UNIQUE INDEX by_expr ON t (lower(qty), id)",
    },
  ],
  options: { strict: true, withoutRowid: false },
  sql: "CREATE TABLE t (id INTEGER PRIMARY KEY, qty INT DEFAULT 1, twice AS (qty * 2))",
  triggers: [],
};

/** The loaded definition as the backend gets it back for an untouched editor: no stored SQL. */
const untouched: SqliteTableDef = {
  ...loaded,
  columns: loaded.columns.map((c) => ({ ...c, renamedFrom: null })),
  indexes: loaded.indexes.map((i) => ({ ...i, sql: null })),
  sql: "",
};

test("an untouched table goes back as it came, partial and expression indexes included", () => {
  const editable = toEditable(loaded);
  const state = startEdit(editable);
  assert.equal(isDirty(state, editable), false);
  assert.deepEqual(
    fromEditable(buildDesired(state, editable), loaded.options),
    untouched,
  );
});

test("a rename and a dropped column reach the desired side", () => {
  const editable = toEditable(loaded);
  let state = startEdit(editable);
  const qty = state.columns[1].uid;
  state = setColumn(state, qty, { name: "amount" });
  state = toggleDropColumn(state, state.columns[2].uid);
  const desired = fromEditable(buildDesired(state, editable), loaded.options);
  assert.deepEqual(
    desired.columns.map((c) => [c.name, c.renamedFrom]),
    [
      ["id", null],
      ["amount", "qty"],
    ],
  );
  // The partial index keeps its condition under the new column name.
  assert.deepEqual(desired.indexes[0], {
    name: "big",
    unique: false,
    columns: [{ name: "amount", desc: true }],
    where: "qty > 10",
    sql: null,
  });
});
