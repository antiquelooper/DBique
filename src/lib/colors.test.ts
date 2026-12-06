// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { colorsCss, NO_COLORS, parseColors } from "./colors.ts";

test("stored colors keep only known tokens with #rrggbb values", () => {
  const parsed = parseColors({
    light: { text: "#AABBCC", bg: "red", nope: "#000000", panel: "#12345" },
    dark: { accent: "#6cb6ff", border: "#444c56; color: red" },
    extra: { text: "#000000" },
  });
  assert.deepEqual(parsed, {
    light: { text: "#aabbcc" },
    dark: { accent: "#6cb6ff" },
  });
});

test("anything but an object of themes reads as no overrides", () => {
  for (const raw of [null, "x", 3, [], { light: "#fff" }])
    assert.deepEqual(parseColors(raw), NO_COLORS);
});

test("overrides become one rule per theme; an accent brings its tint", () => {
  assert.equal(colorsCss(NO_COLORS), "");
  assert.equal(
    colorsCss({ light: { text: "#111111" }, dark: { accent: "#ff8800" } }),
    [
      'html:root[data-theme="light"] { --text: #111111; }',
      'html:root[data-theme="dark"] { --accent: #ff8800; --accent-soft: color-mix(in srgb, #ff8800 22%, transparent); }',
    ].join("\n"),
  );
});
