// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { createElement, Fragment, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import { api } from "./api.ts";
import { confirmAction, confirmWrite } from "./protect.ts";

const conn = (production: boolean) =>
  ({ name: "shop", kind: "mysql", production }) as never;

/** Stubs the backend (text writes when one of its statements starts with a write verb) and records the dialogs. */
function setup(classify?: (text: string) => Promise<boolean>) {
  const calls: string[] = [];
  const asked: string[] = [];
  api.classifyWrites = (_kind, texts) =>
    Promise.all(
      texts.map((text) => {
        calls.push(text);
        return classify
          ? classify(text)
          : Promise.resolve(/(^|;\s*)(drop|delete)/i.test(text));
      }),
    );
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

test("an action's own dialog carries the production warning and turns red, in one dialog", async () => {
  const opts = { title: "Rename", message: "a → b", danger: false };
  const asked: { message: ReactNode; danger?: boolean }[] = [];
  const host = {
    confirm: (o: { message: ReactNode; danger?: boolean }) => {
      asked.push(o);
      return Promise.resolve(true);
    },
  } as never;
  await confirmAction(host, conn(false), opts);
  await confirmAction(host, conn(true), opts);
  assert.equal(asked.length, 2);
  assert.equal(asked[0], opts);
  const html = renderToStaticMarkup(
    createElement(Fragment, null, asked[1].message),
  );
  assert.match(html, /^<strong class="danger"[^>]*>shop .*<\/strong>a → b$/);
  assert.equal(asked[1].danger, true);
});
