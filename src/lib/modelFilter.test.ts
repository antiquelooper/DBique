import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import {
  agentKey,
  hiddenModels,
  menuModels,
  setHiddenModels,
} from "./modelFilter.ts";
import type { AcpModelChoice } from "./types.ts";

const choice = (...values: [string, string][]): AcpModelChoice => ({
  default: values[0][0],
  options: values.map(([value, name]) => ({ value, name, description: "" })),
});

// The shared stub stores nothing; these tests read back what they write.
const store = new Map<string, string>();
Object.assign(globalThis, {
  localStorage: {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => store.set(k, v),
    removeItem: (k: string) => store.delete(k),
  },
});
beforeEach(() => store.clear());

test("a model the agent adds later shows; hidden ones stay hidden", () => {
  setHiddenModels("omp", new Set(["b"]));
  // The agent updated and now also offers "c".
  const models = choice(["a", "A"], ["b", "B"], ["c", "C"]);
  const { picked, rest } = menuModels(models, "a", hiddenModels("omp"));
  assert.equal(picked?.value, "a");
  assert.deepEqual(
    rest.map((o) => o.value),
    ["c"],
  );
});

test("the current model shows even when hidden", () => {
  const models = choice(["a", "A"], ["b", "B"]);
  const { picked, rest } = menuModels(models, "b", new Set(["a", "b"]));
  assert.equal(picked?.value, "b");
  assert.deepEqual(rest, []);
});

test("a hidden alias gives way to the next value with that name", () => {
  const models = choice(["x", "X"], ["h", "Haiku"], ["h-2025", "Haiku"]);
  const { rest } = menuModels(models, "x", new Set(["h"]));
  assert.deepEqual(
    rest.map((o) => o.value),
    ["h-2025"],
  );
});

test("lists are per agent, a custom command is its own agent, and showing all clears the entry", () => {
  const omp = agentKey({ acpAgent: "omp", acpCommand: "omp acp" });
  const custom = agentKey({ acpAgent: "custom", acpCommand: "my-agent --acp" });
  // A preset keeps its list when its pinned command changes.
  assert.equal(omp, agentKey({ acpAgent: "omp", acpCommand: "omp2 acp" }));
  setHiddenModels(omp, new Set(["a"]));
  setHiddenModels(custom, new Set(["b"]));
  assert.deepEqual([...hiddenModels(omp)], ["a"]);
  assert.deepEqual([...hiddenModels(custom)], ["b"]);
  setHiddenModels(omp, new Set());
  assert.equal(
    localStorage.getItem("dbique.hiddenModels"),
    '{"custom:my-agent --acp":["b"]}',
  );
});

test("unreadable storage hides nothing", () => {
  localStorage.setItem("dbique.hiddenModels", "{oops");
  assert.equal(hiddenModels("omp").size, 0);
  localStorage.setItem("dbique.hiddenModels", '{"omp":[1,"a",null]}');
  assert.deepEqual([...hiddenModels("omp")], ["a"]);
});
