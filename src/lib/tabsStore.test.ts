// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { parseSaved } from "./tabsStore.ts";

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
