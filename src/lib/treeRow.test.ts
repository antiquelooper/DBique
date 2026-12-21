import assert from "node:assert/strict";
import { test } from "node:test";
import { sameRow } from "./treeRow";

interface Ctx {
  selected: string | null;
  toggled: ReadonlySet<string>;
}
interface Props {
  name: string;
  ctx: Ctx;
}

const same = sameRow(({ name, ctx }: Props) => ({
  open: ctx.toggled.has(name),
  selected: ctx.selected === name,
}));
const none: ReadonlySet<string> = new Set();

test("a closed row re-renders only when what it shows changed", () => {
  const before = { selected: "a", toggled: none };
  const after = { selected: "b", toggled: none };
  // The selection moved from a to b: c looks the same, a and b do not.
  assert.equal(
    same({ name: "c", ctx: before }, { name: "c", ctx: after }),
    true,
  );
  assert.equal(
    same({ name: "a", ctx: before }, { name: "a", ctx: after }),
    false,
  );
  assert.equal(
    same({ name: "b", ctx: before }, { name: "b", ctx: after }),
    false,
  );
});

test("own props re-render a row even with the same ctx", () => {
  const ctx = { selected: null, toggled: none };
  assert.equal(same({ name: "a", ctx }, { name: "a", ctx }), true);
  assert.equal(same({ name: "a", ctx }, { name: "b", ctx }), false);
});

test("an open row re-renders with every new ctx so the rows below see it", () => {
  const open = new Set(["a"]);
  assert.equal(
    same(
      { name: "a", ctx: { selected: "x", toggled: open } },
      { name: "a", ctx: { selected: "y", toggled: open } },
    ),
    false,
  );
});
