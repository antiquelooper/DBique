// Run with `pnpm test`.
import assert from "node:assert/strict";
import { beforeEach, mock, test } from "node:test";
import { api } from "../api.ts";
import type { SchemaNames } from "../types.ts";
import { invalidateSchema, tablesOf } from "./cache.ts";

let now = 0;
mock.method(Date, "now", () => now);
let calls = 0;
let next: () => Promise<unknown>;
api.schemaNames = () => {
  calls++;
  return next() as Promise<SchemaNames>;
};
const names = (v: string) => v as unknown as SchemaNames;
const flush = () => new Promise((r) => setTimeout(r, 0));
const expire = () => {
  now += 3 * 60_000;
};

beforeEach(() => {
  invalidateSchema();
  calls = 0;
});

test("a fresh hit does not reload", async () => {
  next = async () => names("a");
  assert.equal(await tablesOf("c", "d"), "a");
  assert.equal(await tablesOf("c", "d"), "a");
  assert.equal(calls, 1);
});

test("an expired entry is served at once and reloaded once", async () => {
  next = async () => names("old");
  await tablesOf("c", "d");
  expire();
  let resolve!: (v: unknown) => void;
  next = () => new Promise((r) => (resolve = r));
  assert.equal(await tablesOf("c", "d"), "old");
  assert.equal(await tablesOf("c", "d"), "old");
  assert.equal(calls, 2);
  resolve("new");
  await flush();
  assert.equal(await tablesOf("c", "d"), "new");
  assert.equal(calls, 2);
});

test("a failed reload keeps the old names and a later call retries", async () => {
  next = async () => names("old");
  await tablesOf("c", "d");
  expire();
  next = () => Promise.reject(new Error("down"));
  assert.equal(await tablesOf("c", "d"), "old");
  await flush();
  next = async () => names("new");
  assert.equal(await tablesOf("c", "d"), "old");
  await flush();
  assert.equal(calls, 3);
  assert.equal(await tablesOf("c", "d"), "new");
});

test("an explicit clear waits for fresh names", async () => {
  next = async () => names("old");
  await tablesOf("c", "d");
  invalidateSchema("c", "d");
  next = async () => names("new");
  assert.equal(await tablesOf("c", "d"), "new");
});
