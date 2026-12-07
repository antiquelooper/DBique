// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { NameList, RestoreScan } from "../../../lib/types.ts";
import { restorePreview } from "./restorePreview.ts";

const list = (...names: string[]): NameList => ({
  total: names.length,
  names,
});

// DROP/CREATE TABLE unqualified, qualified with the right-clicked database ("shop") and with
// another one ("prod"), plus a statement of each kind that is not a table's.
const scan: RestoreScan = {
  fileName: "dump.sql",
  bytes: 1,
  statements: 9,
  dropped: list("a"),
  droppedSame: list("shop.b"),
  droppedOther: list("prod.c"),
  created: list("d"),
  createdSame: list("shop.e"),
  createdOther: list("prod.f"),
  routines: list(),
  databaseStatements: list("GRANT"),
  sameDatabase: list("DELETE shop.g"),
};

const names = (l: NameList) => l.names;

test("into this database, Ignore leaves out only the tables of other databases", () => {
  const on = restorePreview(scan, false, true);
  assert.deepEqual(names(on.dropped), ["a", "shop.b"]);
  assert.deepEqual(names(on.created), ["d", "shop.e"]);
  assert.deepEqual(names(on.outside), [
    "GRANT",
    "DROP TABLE prod.c",
    "CREATE TABLE prod.f",
  ]);
  assert.equal(on.dangerous, true);
});

test("into this database, without Ignore everything runs and other databases' drops are red", () => {
  const off = restorePreview(scan, false, false);
  assert.deepEqual(names(off.dropped), ["a", "shop.b", "prod.c"]);
  assert.deepEqual(names(off.created), ["d", "shop.e", "prod.f"]);
  assert.deepEqual(names(off.outside), ["GRANT"]);
  assert.equal(off.dangerous, true);
});

test("into a new database, Ignore also leaves out what names the right-clicked one, and nothing is dangerous", () => {
  const on = restorePreview(scan, true, true);
  assert.deepEqual(names(on.dropped), ["a"]);
  assert.deepEqual(names(on.created), ["d"]);
  assert.deepEqual(names(on.outside), [
    "GRANT",
    "DELETE shop.g",
    "DROP TABLE shop.b",
    "DROP TABLE prod.c",
    "CREATE TABLE shop.e",
    "CREATE TABLE prod.f",
  ]);
  assert.equal(on.dangerous, false);
});

test("into a new database, without Ignore the drops that reach existing databases are dangerous", () => {
  const off = restorePreview(scan, true, false);
  assert.equal(off.dropped.total, 3);
  assert.equal(off.dangerous, true);
  // Only the new, empty database is dropped from: harmless either way.
  const own = { ...scan, droppedSame: list(), droppedOther: list() };
  assert.equal(restorePreview(own, true, false).dangerous, false);
});

test("the skipped total is the number of table statements the restore leaves out", () => {
  // `outside` is what the dialog lists as skipped with Ignore on: GRANT, the write to another
  // database and the four table statements, as the restore's own count of 6 would be.
  assert.equal(restorePreview(scan, true, true).outside.total, 6);
  assert.equal(restorePreview(scan, false, true).outside.total, 3);
});
