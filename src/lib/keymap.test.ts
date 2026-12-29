import assert from "node:assert/strict";
import { test } from "node:test";
import {
  ACTION_IDS,
  ACTIONS,
  type ActionId,
  actionFor,
  bindingOf,
  type Chord,
  chordIssue,
  chordOf,
  chordText,
  conflicts,
  DEFAULTS,
  effectiveOf,
  formatChord,
  idsOf,
  isDefault,
  keysOf,
  monacoKeybinding,
  parseChord,
  parseOverrides,
  resetBindings,
  SCOPES,
  sameChord,
  setBindings,
  tip,
} from "./keymap.ts";

const chord = (text: string): Chord => {
  const c = parseChord(text);
  assert.ok(c, text);
  return c;
};

/** A keydown as a browser reports it. */
const press = (
  key: string,
  code: string,
  mods: Partial<
    Record<"ctrlKey" | "altKey" | "shiftKey" | "metaKey", boolean>
  > = {},
) => ({
  key,
  code,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  metaKey: false,
  ...mods,
});

test("parse and format round trip", () => {
  for (const text of [
    "Ctrl+Shift+Enter",
    "Ctrl+.",
    "Ctrl+W",
    "F1",
    "ArrowUp",
    "Shift+Enter",
    "Ctrl+Alt+Shift+Meta+Tab",
    "Ctrl+/",
  ]) {
    assert.equal(chordText(chord(text)), text);
  }
  // Case, order and spacing are forgiven; the canonical form comes back.
  assert.equal(chordText(chord("shift + ctrl + enter")), "Ctrl+Shift+Enter");
  assert.equal(chordText(chord("ctrl+w")), "Ctrl+W");
  assert.equal(chordText(chord("f5")), "F5");
});

test("malformed chords are rejected", () => {
  for (const text of [
    "",
    "Ctrl",
    "Ctrl+",
    "+W",
    "Ctrl++",
    "Ctrl+Ctrl+W",
    "Hyper+W",
    "Ctrl+Escape",
    "Ctrl+F13",
    "Ctrl+WW",
  ]) {
    assert.equal(parseChord(text), null, text);
  }
});

test("formatChord shows arrows and swaps the modifier names on macOS", () => {
  assert.equal(
    formatChord(chord("Ctrl+Shift+Enter"), false),
    "Ctrl+Shift+Enter",
  );
  assert.equal(formatChord(chord("ArrowUp"), false), "↑");
  assert.equal(formatChord(chord("Ctrl+Alt+K"), true), "Cmd+Option+K");
  assert.equal(formatChord(chord("Meta+K"), true), "Ctrl+K");
});

test("a key press becomes a chord: letters by character, the rest by position", () => {
  assert.deepEqual(
    chordOf(press("Enter", "Enter", { ctrlKey: true, shiftKey: true }), false),
    chord("Ctrl+Shift+Enter"),
  );
  // Upper case (Shift held) is the same letter.
  assert.deepEqual(
    chordOf(press("T", "KeyT", { ctrlKey: true, shiftKey: true }), false),
    chord("Ctrl+Shift+T"),
  );
  // AZERTY: the key at the physical Z position prints W, and W is what counts.
  assert.deepEqual(
    chordOf(press("w", "KeyZ", { ctrlKey: true }), false),
    chord("Ctrl+W"),
  );
  // A Korean IME may report a jamo; the physical key still names the letter.
  assert.deepEqual(
    chordOf(press("ㅈ", "KeyW", { ctrlKey: true }), false),
    chord("Ctrl+W"),
  );
  // `Process` is the IME's copy of a key it sends again after the composition: never a chord.
  assert.equal(
    chordOf(press("Process", "KeyW", { ctrlKey: true }), false),
    null,
  );
  // Punctuation and digits use the position, so Shift does not change them.
  assert.deepEqual(
    chordOf(press(".", "Period", { ctrlKey: true }), false),
    chord("Ctrl+."),
  );
  assert.deepEqual(
    chordOf(press("!", "Digit1", { ctrlKey: true, shiftKey: true }), false),
    chord("Ctrl+Shift+1"),
  );
  assert.deepEqual(chordOf(press("F1", "F1"), false), chord("F1"));
  assert.deepEqual(
    chordOf(press("Enter", "NumpadEnter", { ctrlKey: true }), false),
    chord("Ctrl+Enter"),
  );
  // A lone modifier or Escape is no chord.
  assert.equal(
    chordOf(press("Control", "ControlLeft", { ctrlKey: true })),
    null,
  );
  assert.equal(chordOf(press("Escape", "Escape")), null);
});

test("macOS: Cmd is Ctrl and the Control key is Meta", () => {
  assert.deepEqual(
    chordOf(press("w", "KeyW", { metaKey: true }), true),
    chord("Ctrl+W"),
  );
  assert.deepEqual(
    chordOf(press("w", "KeyW", { ctrlKey: true }), true),
    chord("Meta+W"),
  );
});

test("the defaults parse, and no two actions of a scope share keys", () => {
  for (const id of ACTION_IDS) {
    assert.ok(DEFAULTS[id], id);
    assert.equal(chordIssue(ACTIONS[id].scope, DEFAULTS[id], false), null, id);
  }
  for (const scope of SCOPES) {
    const texts = idsOf(scope).map((id) => chordText(DEFAULTS[id]));
    assert.equal(new Set(texts).size, texts.length, scope);
  }
  assert.equal(chordText(DEFAULTS["mysql.explain"]), "Ctrl+Shift+E");
  assert.equal(chordText(DEFAULTS["redis.run"]), "Enter");
});

test("overrides: unknown ids, malformed and unusable chords are dropped", () => {
  const kept = parseOverrides(
    {
      "mysql.run": "ctrl+shift+r",
      "common.help": null,
      "nope.run": "Ctrl+Q",
      "mysql.stop": "Ctrl+Ctrl+Q",
      "mongodb.run": 5,
      "common.closeTab": "Alt+F4",
      "common.history": "H",
      "redis.complete": "Shift+Tab",
    },
    false,
  );
  assert.deepEqual(kept, {
    "mysql.run": "Ctrl+Shift+R",
    "common.help": null,
    "redis.complete": "Shift+Tab",
  });
  for (const junk of [null, "x", 3, [], undefined]) {
    assert.deepEqual(parseOverrides(junk, false), {});
  }
});

test("effective keymap: defaults, overridden, and cleared", () => {
  const eff = effectiveOf({ "mysql.run": "Ctrl+R", "common.help": null });
  assert.equal(chordText(eff["mysql.run"] as Chord), "Ctrl+R");
  assert.equal(eff["common.help"], null);
  assert.equal(chordText(eff["mysql.runAll"] as Chord), "Ctrl+Shift+Enter");
  // The old default no longer triggers the action.
  assert.equal(actionFor(chord("Ctrl+Enter"), ["mysql", "common"], eff), null);
  assert.equal(actionFor(chord("F1"), ["common"], eff), null);
});

test("an engine's action wins over Common in that engine's tabs only", () => {
  const eff = effectiveOf({ "mysql.run": "Ctrl+W" });
  const ctrlW = chord("Ctrl+W");
  assert.equal(actionFor(ctrlW, ["mysql", "common"], eff), "mysql.run");
  assert.equal(actionFor(ctrlW, ["mongodb", "common"], eff), "common.closeTab");
  assert.equal(actionFor(ctrlW, ["common"], eff), "common.closeTab");
  // MySQL, PostgreSQL, SQLite and MongoDB share their defaults without clashing: each only answers in its own tabs.
  const defaults = effectiveOf({});
  const enter = chord("Ctrl+Enter");
  assert.equal(actionFor(enter, ["mysql", "common"], defaults), "mysql.run");
  assert.equal(
    actionFor(enter, ["postgres", "common"], defaults),
    "postgres.run",
  );
  assert.equal(actionFor(enter, ["sqlite", "common"], defaults), "sqlite.run");
  assert.equal(
    actionFor(enter, ["mongodb", "common"], defaults),
    "mongodb.run",
  );
  assert.equal(actionFor(enter, ["redis", "common"], defaults), null);
});

test("conflicts: same scope, and engine against Common, never engine against engine", () => {
  const eff = effectiveOf({});
  const ids = (id: ActionId, text: string) => conflicts(id, chord(text), eff);
  assert.deepEqual(ids("mysql.stop", "Ctrl+Shift+Enter"), ["mysql.runAll"]);
  assert.deepEqual(ids("mysql.stop", "Ctrl+W"), ["common.closeTab"]);
  assert.deepEqual(ids("common.help", "Ctrl+Enter"), [
    "mysql.run",
    "mariadb.run",
    "postgres.run",
    "sqlite.run",
    "mongodb.run",
  ]);
  assert.deepEqual(ids("mongodb.stop", "Ctrl+Enter"), ["mongodb.run"]);
  assert.deepEqual(ids("postgres.stop", "Ctrl+Shift+Enter"), [
    "postgres.runAll",
  ]);
  assert.deepEqual(ids("redis.clear", "Ctrl+Enter"), []);
  // Its own current chord is not a conflict with itself.
  assert.deepEqual(ids("mysql.run", "Ctrl+Enter"), []);
  // A cleared action holds nothing.
  const cleared = effectiveOf({ "common.closeTab": null });
  assert.deepEqual(conflicts("mysql.stop", chord("Ctrl+W"), cleared), []);
});

test("chordIssue: reserved keys, and keys that type need a modifier", () => {
  const issue = (scope: "common" | "redis", text: string) =>
    chordIssue(scope, chord(text), false);
  assert.equal(issue("common", "Alt+F4"), "reserved");
  assert.equal(issue("common", "Ctrl+Alt+Delete"), "reserved");
  assert.equal(issue("common", "F12"), "reserved");
  assert.equal(issue("common", "Ctrl+Shift+I"), "reserved");
  assert.equal(issue("common", "Meta+K"), "reserved");
  assert.equal(chordIssue("common", chord("Meta+K"), true), null);
  assert.equal(issue("common", "A"), "needsModifier");
  assert.equal(issue("common", "Shift+A"), "needsModifier");
  assert.equal(issue("common", "Enter"), "needsModifier");
  assert.equal(issue("common", "F5"), null);
  assert.equal(issue("common", "Alt+A"), null);
  // The Redis input has its own keys: Enter and arrows are fine, letters are not.
  assert.equal(issue("redis", "Enter"), null);
  assert.equal(issue("redis", "ArrowUp"), null);
  assert.equal(issue("redis", "A"), "needsModifier");
  assert.equal(issue("redis", "Space"), "needsModifier");
});

test("sameChord compares every part", () => {
  assert.ok(sameChord(chord("Ctrl+W"), chord("ctrl+w")));
  assert.ok(!sameChord(chord("Ctrl+W"), chord("Ctrl+Shift+W")));
  assert.ok(!sameChord(chord("Ctrl+W"), null));
  assert.ok(sameChord(null, null));
});

test("Monaco keybindings", () => {
  const KeyMod = { CtrlCmd: 2048, Shift: 1024, Alt: 512, WinCtrl: 256 };
  const KeyCode = { Enter: 3, Period: 84, KeyW: 56, UpArrow: 16, F1: 59 };
  const mk = (text: string) => monacoKeybinding(chord(text), KeyMod, KeyCode);
  assert.equal(mk("Ctrl+Shift+Enter"), 2048 | 1024 | 3);
  assert.equal(mk("Ctrl+."), 2048 | 84);
  assert.equal(mk("Ctrl+Alt+W"), 2048 | 512 | 56);
  assert.equal(mk("Meta+W"), 256 | 56);
  assert.equal(mk("ArrowUp"), 16);
  assert.equal(mk("F1"), 59);
  // A key this Monaco has no code for.
  assert.equal(mk("Ctrl+Q"), null);
});

test("the store keeps only what differs from the defaults", () => {
  const data = new Map<string, string>();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (k: string) => data.get(k) ?? null,
      setItem: (k: string, v: string) => void data.set(k, v),
      removeItem: (k: string) => void data.delete(k),
    },
  });
  const stored = () => JSON.parse(data.get("dbique.keymap") ?? "{}");

  setBindings([["mysql.run", chord("Ctrl+R")]]);
  assert.deepEqual(stored(), { "mysql.run": "Ctrl+R" });
  assert.ok(!isDefault("mysql.run"));
  assert.ok(sameChord(bindingOf("mysql.run"), chord("Ctrl+R")));

  // Back to the default drops the entry; a cleared action stays as null.
  setBindings([
    ["mysql.run", chord("Ctrl+Enter")],
    ["common.help", null],
  ]);
  assert.deepEqual(stored(), { "common.help": null });
  assert.equal(tip("User manual", "common.help"), "User manual");
  assert.equal(keysOf("common.help"), "");

  resetBindings(["common.help"]);
  assert.equal(data.has("dbique.keymap"), false);
  assert.ok(isDefault("common.help"));
  assert.match(tip("User manual", "common.help"), /^User manual \(.*F1\)$/);
});
