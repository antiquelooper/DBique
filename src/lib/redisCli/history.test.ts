import assert from "node:assert/strict";
import { test } from "node:test";
import { HISTORY_MAX, newer, older, remember, search } from "./history.ts";

test("remembers trimmed commands, newest last, without repeating the newest", () => {
  let list: string[] = [];
  for (const line of ["GET a", "  GET a  ", "", "   ", "SET a 1", "GET a"]) {
    list = remember(list, line);
  }
  assert.deepEqual(list, ["GET a", "SET a 1", "GET a"]);
});

test("keeps the last 500", () => {
  let list: string[] = [];
  for (let i = 0; i < HISTORY_MAX + 20; i++) list = remember(list, `GET k${i}`);
  assert.equal(list.length, HISTORY_MAX);
  assert.equal(list[0], "GET k20");
  assert.equal(list[HISTORY_MAX - 1], `GET k${HISTORY_MAX + 19}`);
});

test("never keeps a command that carries a password", () => {
  let list: string[] = [];
  for (const line of [
    "AUTH s3cret",
    "auth user s3cret",
    "CONFIG SET requirepass s3cret",
    "config set masterauth s3cret",
    "ACL SETUSER app on >s3cret ~* +@all",
    "HELLO 3 AUTH user s3cret",
    "MIGRATE host 6379 key 0 5000 AUTH s3cret",
    'MIGRATE host 6379 "" 0 5000 AUTH2 user s3cret KEYS a',
    "GET auth",
  ]) {
    list = remember(list, line);
  }
  assert.deepEqual(list, ["GET auth"], "a key named auth is fine");
});

test("up and down walk the history and come back to what was typed", () => {
  const list = ["one", "two", "three"];
  const first = older(list, null, "draft");
  assert.deepEqual(first, { browse: { at: 2, draft: "draft" }, text: "three" });
  const second = older(list, first?.browse ?? null, "three");
  assert.equal(second?.text, "two");
  assert.equal(
    second?.browse.draft,
    "draft",
    "the draft is kept from the start",
  );
  const third = older(list, second?.browse ?? null, "two");
  assert.equal(third?.text, "one");
  assert.equal(
    older(list, third?.browse ?? null, "one"),
    null,
    "nothing older",
  );

  const back = newer(list, third?.browse ?? null);
  assert.equal(back?.text, "two");
  const last = newer(list, back?.browse ?? null);
  assert.equal(last?.text, "three");
  const done = newer(list, last?.browse ?? null);
  assert.deepEqual(done, { browse: null, text: "draft" });
  assert.equal(newer(list, null), null, "not browsing");
  assert.equal(older([], null, "x"), null);
});

test("reverse search finds the newest match, then older ones", () => {
  const list = ["SET user:1 a", "GET user:1", "HGETALL cart", "get USER:2"];
  const first = search(list, "user", list.length);
  assert.equal(first, 3, "ignores case");
  const second = search(list, "user", first);
  assert.equal(second, 1);
  assert.equal(search(list, "user", second), 0);
  assert.equal(search(list, "user", 0), -1);
  assert.equal(search(list, "nothing", list.length), -1);
  assert.equal(search(list, "", list.length), -1);
  assert.equal(search(list, "cart", 100), 2);
});
