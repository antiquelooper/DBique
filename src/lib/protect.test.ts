// Run with `pnpm test`.
import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

// The app's modules import each other without extensions and read browser globals; Node does neither.
registerHooks({
  resolve(specifier, context, next) {
    try {
      return next(specifier, context);
    } catch (e) {
      if (!specifier.startsWith(".")) throw e;
      for (const suffix of [".ts", "/index.ts"]) {
        try {
          return next(specifier + suffix, context);
        } catch {}
      }
      throw e;
    }
  },
});
Object.assign(globalThis, {
  localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
  document: { documentElement: {} },
});

const { api } = await import("./api.ts");
const { confirmWrite } = await import("./protect.ts");

const conn = (production: boolean) =>
  ({ name: "shop", kind: "mysql", production }) as never;

/** Stubs the backend (text writes when one of its statements starts with a write verb) and records the dialogs. */
function setup(classify?: (text: string) => Promise<boolean>) {
  const calls: string[] = [];
  const asked: string[] = [];
  api.classifyWrite = (_kind, text) => {
    calls.push(text);
    return classify
      ? classify(text)
      : Promise.resolve(/(^|;\s*)(drop|delete)/i.test(text));
  };
  const host = {
    confirm: (o: { message: string }) => {
      asked.push(o.message);
      return Promise.resolve(true);
    },
  } as never;
  return { calls, asked, host };
}

test("a connection that is not production never asks and never calls the backend", async () => {
  const { calls, asked, host } = setup();
  assert.equal(await confirmWrite(host, conn(false), ["DROP TABLE a"]), true);
  assert.deepEqual([calls, asked], [[], []]);
});

test("production asks nothing for reads", async () => {
  const { asked, host } = setup();
  assert.equal(await confirmWrite(host, conn(true), ["SELECT 1"]), true);
  assert.deepEqual(asked, []);
});

test("the dialog shows the write, even after a long read", async () => {
  const { asked, host } = setup();
  const read = `SELECT ${"x, ".repeat(200)}y FROM t`;
  await confirmWrite(host, conn(true), [read, "DROP TABLE orders"]);
  assert.equal(asked.length, 1);
  assert.match(asked[0], /DROP TABLE orders/);
  assert.doesNotMatch(asked[0], /SELECT/);
});

test("more than three writes are counted, not listed", async () => {
  const { asked, host } = setup();
  const writes = ["a", "b", "c", "d", "e"].map((n) => `DELETE FROM ${n}`);
  await confirmWrite(host, conn(true), writes);
  assert.match(asked[0], /DELETE FROM c/);
  assert.doesNotMatch(asked[0], /DELETE FROM d/);
  assert.match(asked[0], /2 more/);
});

test("a statement that cannot be classified counts as a write", async () => {
  const { asked, host } = setup(() => Promise.reject(new Error("down")));
  await confirmWrite(host, conn(true), ["SELECT 1"]);
  assert.equal(asked.length, 1);
});
