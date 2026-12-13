// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { PgBackend } from "../../../lib/types.ts";
import {
  isClient,
  settingHaystack,
  settingText,
  startText,
} from "./serverFormat.ts";

const s = (value: string, unit: string | null) => ({
  name: "x",
  value,
  unit,
});

test("memory settings show as bytes, whatever their unit", () => {
  assert.equal(settingText(s("16384", "8kB")), "128.0 MB");
  assert.equal(settingText(s("4096", "kB")), "4.0 MB");
  assert.equal(settingText(s("1024", "MB")), "1.0 GB");
  assert.equal(settingText(s("8192", "B")), "8.0 KB");
});

test("-1 and other units keep the server's number", () => {
  assert.equal(settingText(s("-1", "kB")), "-1");
  assert.equal(settingText(s("5000", "ms")), "5000 ms");
  assert.equal(settingText(s("100", null)), "100");
  assert.equal(settingText(s("on", null)), "on");
});

test("a settings search finds the value as shown as well as the server's", () => {
  const shared = { name: "shared_buffers", value: "16384", unit: "8kB" };
  assert.ok(settingHaystack(shared).includes("128.0 mb"));
  assert.ok(settingHaystack(shared).includes("16384"));
  assert.ok(settingHaystack(shared).includes("shared_"));
  assert.ok(!settingHaystack(shared).includes("256"));
});

test("only client backends can be cancelled or ended", () => {
  const b = (kind: string) => ({ kind }) as PgBackend;
  assert.equal(isClient(b("client backend")), true);
  assert.equal(isClient(b("checkpointer")), false);
  assert.equal(isClient(b("autovacuum launcher")), false);
});

test("a start time shows the date only when it is not today", () => {
  const noon = new Date(2026, 11, 13, 12, 0, 0).getTime();
  const earlier = new Date(2026, 11, 13, 9, 30, 5).getTime();
  const yesterday = new Date(2026, 11, 12, 23, 59, 0).getTime();
  assert.equal(
    startText(earlier, noon, "en-US"),
    new Date(earlier).toLocaleTimeString("en-US"),
  );
  assert.equal(
    startText(yesterday, noon, "en-US"),
    new Date(yesterday).toLocaleString("en-US"),
  );
});
