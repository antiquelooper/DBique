// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { IDLE, LOG } from "./run/model.ts";
import {
  add,
  find,
  type KeyTab,
  mountedTabs,
  moveDb,
  parseSaved,
  patchQuery,
  pin,
  type QueryTab,
  recentQuery,
  remove,
  type State,
  sessionOf,
  show,
  showKey,
  shownOf,
  snapshotTabs,
  type Tab,
  targetOf,
} from "./tabsStore.ts";
import type { Connection, ScriptResult } from "./types.ts";

const panel = (title: unknown) => ({
  kind: "panel",
  pinned: false,
  id: "panel\0c1\0mysql.server\0",
  connId: "c1",
  panel: "mysql.server",
  title,
  props: {},
});

test("panel tabs come back with a translated or a plain title", () => {
  const keyed = { key: "menus.serverInfo", params: { db: 3 } };
  const saved = parseSaved({
    tabs: [panel(keyed), panel("shop"), panel(42), panel({ params: {} })],
    active: 1,
  });
  assert.deepEqual(
    saved?.tabs.map((t) => t.kind === "panel" && t.title),
    [keyed, "shop"],
  );
  assert.equal(saved?.active, 1);
});

const query = (id: string, connId = "c1"): QueryTab => ({
  kind: "query",
  id,
  connId,
  title: null,
  object: null,
  seq: 1,
  run: IDLE,
});

const key = (name: string, preview: boolean, connId = "c1"): KeyTab => ({
  kind: "key",
  id: `${connId}/${name}`,
  connId,
  db: "0",
  key: name,
  type: "string",
  preview,
});

/** Tabs opened left to right, the last one shown. */
const opened = (...tabs: Tab[]) =>
  tabs.reduce<State>((s, t) => add(s, t), {
    tabs: [],
    active: null,
    recent: [],
  });

const ids = (s: State) => s.tabs.map((t) => t.id);

test("showing a tab moves it to the front of the recent list once", () => {
  const s = show(opened(query("a"), query("b"), query("c")), "a");
  assert.equal(s.active, "a");
  assert.deepEqual(s.recent, ["a", "c", "b"]);
});

test("closing the shown tab shows the nearest one to its right that stays", () => {
  const s = show(opened(query("a"), query("b"), query("c"), query("d")), "b");
  const after = remove(s, ["b", "c"]);
  assert.deepEqual(ids(after), ["a", "d"]);
  assert.equal(after.active, "d");
  assert.deepEqual(after.recent, ["d", "a"]);
});

test("closing the shown last tab shows its left neighbour, not the recent one", () => {
  const s = show(opened(query("a"), query("b"), query("c")), "a");
  const after = remove(show(s, "c"), ["c"]);
  assert.equal(after.active, "b");
});

test("closing other tabs keeps the shown one; closing all leaves none shown", () => {
  const s = opened(query("a"), query("b"), query("c"));
  const others = remove(s, ["a", "b"]);
  assert.equal(others.active, "c");
  assert.deepEqual(others.recent, ["c"]);
  const none = remove(s, ["a", "b", "c"]);
  assert.deepEqual(none, { tabs: [], active: null, recent: [] });
});

test("a preview key replaces the connection's preview tab in place", () => {
  const s = opened(key("old", true), query("q"), key("other", true, "c2"));
  const after = showKey(s, key("new", true));
  assert.deepEqual(ids(after), ["c1/new", "q", "c2/other"]);
  assert.equal(after.active, "c1/new");
  assert.deepEqual(after.recent, ["c1/new", "c2/other", "q"]);
});

test("a key opened for keeps takes a new tab beside the preview", () => {
  const after = showKey(opened(key("old", true)), key("new", false));
  assert.deepEqual(ids(after), ["c1/old", "c1/new"]);
  assert.equal(after.active, "c1/new");
});

test("opening an open key shows it without a second tab, and keeps a preview opened for keeps", () => {
  const s = opened(key("k", true), query("q"));
  const again = showKey(s, key("k", true));
  assert.deepEqual(ids(again), ["c1/k", "q"]);
  assert.equal(again.active, "c1/k");
  assert.equal((again.tabs[0] as KeyTab).preview, true);
  const kept = showKey(s, key("k", false));
  assert.deepEqual(ids(kept), ["c1/k", "q"]);
  assert.equal((kept.tabs[0] as KeyTab).preview, false);
});

test("pinning keeps a preview key and moves it after the pinned tabs", () => {
  const s = pin(opened(query("a"), query("b"), key("k", true)), "a", true);
  const after = pin(s, "c1/k", true);
  assert.deepEqual(ids(after), ["a", "c1/k", "b"]);
  const k = after.tabs[1] as KeyTab & { pinned?: boolean };
  assert.equal(k.pinned, true);
  assert.equal(k.preview, false);
});

test("unpinning moves a tab before the unpinned ones and leaves a preview a preview", () => {
  const s = opened(key("k", true), query("a"), query("b"));
  const pinned = pin(pin(s, "a", true), "b", true);
  assert.deepEqual(ids(pinned), ["a", "b", "c1/k"]);
  const after = pin(pinned, "a", false);
  assert.deepEqual(ids(after), ["b", "a", "c1/k"]);
  assert.equal((after.tabs[2] as KeyTab).preview, true);
});

test("a connection's recent query tab is the one shown last, past other connections and kinds", () => {
  const s = opened(query("a"), query("b", "c2"), key("k", false), query("c"));
  const later = show(show(show(s, "a"), "c1/k"), "b");
  assert.equal(recentQuery(later, "c1")?.id, "a");
  assert.equal(recentQuery(later, "c3"), undefined);
});

test("a query tab shows its picked result; any other tab id gives the log", () => {
  const s = opened(
    { ...query("a"), run: { ...IDLE, shown: 2 } },
    key("k", false),
  );
  assert.equal(shownOf(s, "a"), 2);
  assert.equal(shownOf(s, "c1/k"), LOG);
  assert.equal(shownOf(s, "gone"), LOG);
});

const tableTab = (id: string): QueryTab => ({
  ...query(id),
  db: "shop",
  object: "c1\0shop\0events",
});

test("a table's tab leaves its table only when it moves to another database", () => {
  const moved = find(moveDb(opened(tableTab("t")), "t", "shop_v2"), "t");
  assert.equal(moved?.kind === "query" && moved.db, "shop_v2");
  assert.equal(moved?.kind === "query" && moved.object, null);
  const same = find(moveDb(opened(tableTab("t")), "t", "shop"), "t");
  assert.equal(same?.kind === "query" && same.object, "c1\0shop\0events");
});

test("a tab's schema belongs to its database: another database clears it", () => {
  const pg = (patch: Partial<QueryTab>) => ({
    ...query("p"),
    db: "shop",
    schema: "sales",
    ...patch,
  });
  const shown = (s: State) => {
    const t = find(s, "p");
    return t?.kind === "query" ? t : undefined;
  };
  assert.equal(shown(moveDb(opened(pg({})), "p", "other"))?.schema, undefined);
  assert.equal(shown(moveDb(opened(pg({})), "p", "shop"))?.schema, "sales");
  // A tab on the default database has not named one, so naming it is no move.
  const home = shown(
    patchQuery(opened(pg({ db: undefined })), "p", { db: "shop" }),
  );
  assert.equal(home?.schema, "sales");
  // A tree click on a schema picks the database and the schema together.
  const click = shown(
    patchQuery(opened(pg({})), "p", { db: "other", schema: "audit" }),
  );
  assert.deepEqual([click?.db, click?.schema], ["other", "audit"]);
});

test("a saved query tab brings its schema and kept session back", () => {
  const saved = parseSaved({
    tabs: [
      {
        kind: "query",
        pinned: false,
        connId: "c1",
        db: "shop",
        title: null,
        object: null,
        seq: 1,
        text: "SELECT 1",
        schema: "sales",
        keep: true,
        // Never saved, never trusted.
        txn: true,
      },
      {
        kind: "query",
        pinned: false,
        connId: "c1",
        title: null,
        object: null,
        seq: 2,
        text: "",
      },
      {
        kind: "query",
        pinned: false,
        connId: "c1",
        title: null,
        object: null,
        seq: 3,
        text: "",
        schema: 7,
      },
    ],
    active: 0,
  });
  const [first, second] = saved?.tabs ?? [];
  assert.equal(saved?.tabs.length, 2);
  assert.deepEqual(
    first.kind === "query" && [first.schema, first.keep, "txn" in first],
    ["sales", true, false],
  );
  assert.deepEqual(second.kind === "query" && [second.schema, second.keep], [
    undefined,
    undefined,
  ]);
});

const sqlite: Connection = {
  id: "s1",
  name: "app.db",
  folderId: null,
  kind: "sqlite",
  host: "",
  port: 0,
  username: null,
  database: null,
  tls: false,
  srv: false,
  production: false,
  readOnly: false,
  ssh: null,
  authDatabase: null,
  file: "C:\\data\\app.db",
};

test("a tab that keeps its session names it, and resumes it once it opened or holds a transaction", () => {
  const tab = { ...query("q", "s1"), keep: true };
  const target = (patch: Partial<QueryTab>) =>
    targetOf({ ...tab, ...patch }, sqlite, null);
  assert.deepEqual(target({}), {
    connId: "s1",
    db: null,
    schema: null,
    keep: "q",
    resumed: false,
  });
  assert.equal(target({ opened: true }).resumed, true);
  assert.equal(target({ txn: true }).resumed, true);
  // Off: a connection of its own per run, never a loss.
  assert.deepEqual(
    [
      target({ keep: false, opened: true }).keep,
      target({ keep: false, opened: true }).resumed,
    ],
    [null, false],
  );
});

test("a run on a kept session sets the transaction from what the connection reports", () => {
  const kept = { ...query("q", "s1"), keep: true, txn: true };
  const ran = (res: Partial<ScriptResult>) =>
    sessionOf(kept, { outcomes: [], cancelled: false, ...res });
  assert.deepEqual(ran({ transaction: true }), { txn: true, opened: true });
  // Stop took the transaction back with it: none is open, the connection still is.
  assert.deepEqual(ran({ cancelled: true, rolledBack: true }), {
    txn: false,
    opened: true,
  });
  assert.deepEqual(ran({ ended: true, lost: true }), {
    txn: false,
    opened: false,
  });
  // A tab without a kept session has no such state.
  assert.deepEqual(
    sessionOf(query("p", "s1"), {
      outcomes: [],
      cancelled: false,
      transaction: true,
    }),
    {},
  );
});

test("restored tabs mount when first shown, then stay until closed", () => {
  // As restoring does: every tab added at once, the saved one shown.
  const restored = show(
    {
      tabs: [query("a"), key("k", false), query("b")],
      active: null,
      recent: [],
    },
    "b",
  );
  let mounted = mountedTabs(restored, new Set());
  assert.deepEqual([...mounted], ["b"]);
  const switched = show(restored, "a");
  mounted = mountedTabs(switched, mounted);
  assert.deepEqual([...mounted], ["a", "b"]);
  // Closing a never-shown tab and reopening it (a new tab, shown) mounts it then.
  const closed = remove(switched, ["c1/k"]);
  mounted = mountedTabs(closed, mounted);
  assert.deepEqual([...mounted], ["a", "b"]);
  mounted = mountedTabs(add(closed, key("k", false)), mounted);
  assert.deepEqual([...mounted], ["a", "b", "c1/k"]);
});

test("a never-shown restored query tab saves the text and settings it came back with", () => {
  const tabs: Tab[] = [
    { ...query("q1"), title: "orders", db: "shop", pinned: true },
    { ...query("q2", "c2"), db: "app", schema: "audit", keep: true, seq: 3 },
    key("k", true),
  ];
  const s = show({ tabs, active: null, recent: [] }, "q1");
  assert.deepEqual([...mountedTabs(s, new Set())], ["q1"]);
  // Query text lives in a per-tab store keyed by tab id, filled on restore.
  const texts = new Map([
    ["q1", "SELECT 1"],
    ["q2", "SELECT 2"],
  ]);
  const saved = snapshotTabs(s, (t) => texts.get(t.id) ?? "");
  assert.deepEqual(saved, {
    active: 0,
    tabs: [
      {
        kind: "query",
        pinned: true,
        connId: "c1",
        db: "shop",
        title: "orders",
        object: null,
        seq: 1,
        text: "SELECT 1",
        schema: undefined,
        keep: undefined,
      },
      {
        kind: "query",
        pinned: false,
        connId: "c2",
        db: "app",
        title: null,
        object: null,
        seq: 3,
        text: "SELECT 2",
        schema: "audit",
        keep: true,
      },
      {
        kind: "key",
        pinned: false,
        connId: "c1",
        db: "0",
        key: "k",
        type: "string",
        preview: true,
      },
    ],
  });
  assert.deepEqual(parseSaved(JSON.parse(JSON.stringify(saved))), saved);
});
