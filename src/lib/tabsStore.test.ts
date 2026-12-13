// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { IDLE, LOG } from "./run/model.ts";
import {
  add,
  find,
  type KeyTab,
  moveDb,
  parseSaved,
  pin,
  type QueryTab,
  recentQuery,
  remove,
  type State,
  show,
  showKey,
  shownOf,
  type Tab,
} from "./tabsStore.ts";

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

const tableTab = (id: string, title: string): QueryTab => ({
  ...query(id),
  db: "shop",
  title,
  object: "c1\0shop\0events",
  seq: 0,
});

test("a table's tab moved to another database becomes the next unnamed Query tab", () => {
  const s = moveDb(opened(query("a"), tableTab("t", "events")), "t", "shop_v2");
  const t = find(s, "t");
  assert.equal(t?.kind === "query" && t.db, "shop_v2");
  assert.equal(t?.kind === "query" && t.object, null);
  assert.equal(t?.kind === "query" && t.title, null);
  assert.equal(t?.kind === "query" && t.seq, 2);
});

test("a table's tab keeps its table in its own database, and a name the user gave elsewhere", () => {
  const same = find(moveDb(opened(tableTab("t", "events")), "t", "shop"), "t");
  assert.equal(same?.kind === "query" && same.object, "c1\0shop\0events");
  assert.equal(same?.kind === "query" && same.title, "events");
  const renamed = find(
    moveDb(opened(tableTab("t", "Weekly report")), "t", "shop_v2"),
    "t",
  );
  assert.equal(renamed?.kind === "query" && renamed.object, null);
  assert.equal(renamed?.kind === "query" && renamed.title, "Weekly report");
});
