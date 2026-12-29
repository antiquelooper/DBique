import { useSyncExternalStore } from "react";
import type { TextKey } from "./i18n";
import type { Kind } from "./types";

/**
 * User-configurable shortcuts. Every shortcut the app handles is an action in
 * `ACTIONS` with a default chord. The user's changes are the only thing stored (`dbique.keymap`);
 * code asks the registry, never a hard-coded key.
 *
 * Keys are read from the event, not from the layout alone: a Latin letter is taken from `e.key`
 * (so AZERTY users press the letter printed on the key), anything else (digits, punctuation, and
 * letters while a non-Latin layout is active, when `e.key` is a jamo) from the physical position,
 * `e.code`. `Process` (a key an IME took mid-composition) is skipped: the key comes again after.
 *
 * "Ctrl" is the primary modifier: Ctrl, or Cmd on macOS. "Meta" is the other one: the Windows key,
 * which the OS keeps for itself, or Ctrl on macOS.
 */
export interface Chord {
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
  meta: boolean;
  /** A name from `KEYS`: `W`, `5`, `Enter`, `ArrowUp`, `F1`, `.` … */
  key: string;
}

/** Where an action works. An engine's actions win over Common ones inside that engine's tabs. */
export type Scope = "common" | Kind;
export const SCOPES: readonly Scope[] = [
  "common",
  "mysql",
  "mariadb",
  "postgres",
  "sqlite",
  "mongodb",
  "redis",
];

const act = (scope: Scope, label: TextKey, key: string) =>
  ({ scope, label, key }) as const;

export const ACTIONS = {
  "common.closeTab": act("common", "keymap.act.closeTab", "Ctrl+W"),
  "common.reopenTab": act("common", "keymap.act.reopenTab", "Ctrl+Shift+T"),
  "common.history": act("common", "keymap.act.history", "Ctrl+H"),
  "common.findResults": act("common", "keymap.act.findResults", "Ctrl+F"),
  "common.applyEdits": act("common", "keymap.act.applyEdits", "Ctrl+S"),
  "common.focusTree": act("common", "keymap.act.focusTree", "Ctrl+P"),
  "common.help": act("common", "keymap.act.help", "F1"),

  "mysql.run": act("mysql", "keymap.act.run", "Ctrl+Enter"),
  "mysql.runAll": act("mysql", "keymap.act.runAll", "Ctrl+Shift+Enter"),
  "mysql.explain": act("mysql", "keymap.act.explain", "Ctrl+Shift+E"),
  "mysql.stop": act("mysql", "keymap.act.stop", "Ctrl+."),
  "mysql.format": act("mysql", "keymap.act.format", "Alt+Shift+F"),

  "mariadb.run": act("mariadb", "keymap.act.run", "Ctrl+Enter"),
  "mariadb.runAll": act("mariadb", "keymap.act.runAll", "Ctrl+Shift+Enter"),
  "mariadb.explain": act("mariadb", "keymap.act.explain", "Ctrl+Shift+E"),
  "mariadb.stop": act("mariadb", "keymap.act.stop", "Ctrl+."),
  "mariadb.format": act("mariadb", "keymap.act.format", "Alt+Shift+F"),

  "postgres.run": act("postgres", "keymap.act.run", "Ctrl+Enter"),
  "postgres.runAll": act("postgres", "keymap.act.runAll", "Ctrl+Shift+Enter"),
  "postgres.explain": act("postgres", "keymap.act.explain", "Ctrl+Shift+E"),
  "postgres.stop": act("postgres", "keymap.act.stop", "Ctrl+."),
  "postgres.format": act("postgres", "keymap.act.format", "Alt+Shift+F"),

  "sqlite.run": act("sqlite", "keymap.act.run", "Ctrl+Enter"),
  "sqlite.runAll": act("sqlite", "keymap.act.runAll", "Ctrl+Shift+Enter"),
  "sqlite.explain": act("sqlite", "keymap.act.explain", "Ctrl+Shift+E"),
  "sqlite.stop": act("sqlite", "keymap.act.stop", "Ctrl+."),
  "sqlite.format": act("sqlite", "keymap.act.format", "Alt+Shift+F"),

  "mongodb.run": act("mongodb", "keymap.act.run", "Ctrl+Enter"),
  "mongodb.runAll": act("mongodb", "keymap.act.runAll", "Ctrl+Shift+Enter"),
  "mongodb.explain": act("mongodb", "keymap.act.explain", "Ctrl+Shift+E"),
  "mongodb.stop": act("mongodb", "keymap.act.stop", "Ctrl+."),
  "mongodb.format": act("mongodb", "keymap.act.format", "Alt+Shift+F"),

  "redis.run": act("redis", "keymap.act.redisRun", "Enter"),
  "redis.newline": act("redis", "keymap.act.redisNewline", "Shift+Enter"),
  "redis.historyPrev": act("redis", "keymap.act.redisPrev", "ArrowUp"),
  "redis.historyNext": act("redis", "keymap.act.redisNext", "ArrowDown"),
  "redis.searchHistory": act("redis", "keymap.act.redisSearch", "Ctrl+R"),
  "redis.complete": act("redis", "keymap.act.redisComplete", "Tab"),
  "redis.clear": act("redis", "keymap.act.redisClear", "Ctrl+L"),
} as const;

export type ActionId = keyof typeof ACTIONS;
export const ACTION_IDS = Object.keys(ACTIONS) as ActionId[];
export const scopeOf = (id: ActionId): Scope => ACTIONS[id].scope;
/** The actions of a scope, in registry order. */
export const idsOf = (scope: Scope) =>
  ACTION_IDS.filter((id) => scopeOf(id) === scope);

/** The editor actions an engine has under the same names. Redis tabs have a CLI, not an editor, and never ask. */
export const editorAction = (
  kind: Kind,
  name: "run" | "runAll" | "explain" | "stop",
): ActionId => `${kind === "redis" ? "mysql" : kind}.${name}`;

// ---- keys

interface KeyInfo {
  /** Name in a chord. */
  key: string;
  /** `KeyboardEvent.code` of the physical key. */
  code: string;
  /** Name in Monaco's `KeyCode`. */
  monaco: string;
}

const named = (key: string, code: string, monaco = code): KeyInfo => ({
  key,
  code,
  monaco,
});

// Escape is not here on purpose: it cancels and closes things everywhere.
const KEYS: KeyInfo[] = [
  ..."ABCDEFGHIJKLMNOPQRSTUVWXYZ".split("").map((k) => named(k, `Key${k}`)),
  ..."0123456789".split("").map((k) => named(k, `Digit${k}`)),
  ...Array.from({ length: 12 }, (_, i) => named(`F${i + 1}`, `F${i + 1}`)),
  named("Enter", "Enter"),
  named("Tab", "Tab"),
  named("Space", "Space"),
  named("Backspace", "Backspace"),
  named("Delete", "Delete"),
  named("Insert", "Insert"),
  named("Home", "Home"),
  named("End", "End"),
  named("PageUp", "PageUp"),
  named("PageDown", "PageDown"),
  named("ArrowUp", "ArrowUp", "UpArrow"),
  named("ArrowDown", "ArrowDown", "DownArrow"),
  named("ArrowLeft", "ArrowLeft", "LeftArrow"),
  named("ArrowRight", "ArrowRight", "RightArrow"),
  named(".", "Period"),
  named(",", "Comma"),
  named("/", "Slash"),
  named(";", "Semicolon"),
  named("'", "Quote"),
  named("[", "BracketLeft"),
  named("]", "BracketRight"),
  named("\\", "Backslash"),
  named("-", "Minus"),
  named("=", "Equal"),
  named("`", "Backquote"),
];
const BY_KEY = new Map(KEYS.map((k) => [k.key.toLowerCase(), k]));
const BY_CODE = new Map(KEYS.map((k) => [k.code, k]));
BY_CODE.set("NumpadEnter", named("Enter", "Enter"));

const GLYPH: Record<string, string> = {
  ArrowUp: "↑",
  ArrowDown: "↓",
  ArrowLeft: "←",
  ArrowRight: "→",
};

export const IS_MAC =
  typeof navigator !== "undefined" && /Mac/.test(navigator.platform);

/** The key that deletes the focused item: Delete, or Backspace on a Mac, whose keyboards have no Delete key. */
export const isDeleteKey = (e: Pick<KeyboardEvent, "key">) =>
  e.key === "Delete" || (IS_MAC && e.key === "Backspace");

// ---- chords

export function parseChord(text: string): Chord | null {
  const parts = text.split("+").map((p) => p.trim());
  const last = parts.pop();
  const info = last === undefined ? undefined : BY_KEY.get(last.toLowerCase());
  if (!info) return null;
  const chord: Chord = {
    ctrl: false,
    alt: false,
    shift: false,
    meta: false,
    key: info.key,
  };
  for (const part of parts) {
    const mod = part.toLowerCase();
    if (mod !== "ctrl" && mod !== "alt" && mod !== "shift" && mod !== "meta") {
      return null;
    }
    if (chord[mod]) return null;
    chord[mod] = true;
  }
  return chord;
}

/** The stored form, the same on every platform: `Ctrl+Shift+Enter`. */
export function chordText(c: Chord): string {
  const mods = [
    c.ctrl && "Ctrl",
    c.alt && "Alt",
    c.shift && "Shift",
    c.meta && "Meta",
  ];
  return [...mods.filter(Boolean), c.key].join("+");
}

/** What the user sees: `Ctrl+Shift+Enter`, `↑`; on macOS `Cmd` stands for Ctrl and `Ctrl` for Meta. */
export function formatChord(c: Chord, mac = IS_MAC): string {
  const names = mac
    ? ["Cmd", "Option", "Shift", "Ctrl"]
    : ["Ctrl", "Alt", "Shift", "Meta"];
  const mods = [c.ctrl, c.alt, c.shift, c.meta].flatMap((on, i) =>
    on ? [names[i]] : [],
  );
  return [...mods, GLYPH[c.key] ?? c.key].join("+");
}

export const sameChord = (a: Chord | null, b: Chord | null) =>
  a === b ||
  (a !== null &&
    b !== null &&
    a.key === b.key &&
    a.ctrl === b.ctrl &&
    a.alt === b.alt &&
    a.shift === b.shift &&
    a.meta === b.meta);

type KeyEvent = Pick<
  KeyboardEvent,
  "key" | "code" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey"
>;

/** The chord a key press makes; null for a lone modifier or a key chords cannot use. */
export function chordOf(e: KeyEvent, mac = IS_MAC): Chord | null {
  // A Windows IME reports a key pressed mid-composition as `Process` and then sends the key
  // again as itself once the composition ends; reading both would run the action twice.
  if (e.key === "Process") return null;
  const key = /^[a-z]$/i.test(e.key)
    ? e.key.toUpperCase()
    : BY_CODE.get(e.code)?.key;
  if (!key) return null;
  return {
    ctrl: mac ? e.metaKey : e.ctrlKey,
    alt: e.altKey,
    shift: e.shiftKey,
    meta: mac ? e.ctrlKey : e.metaKey,
    key,
  };
}

export type Issue = "reserved" | "needsModifier";

// Keys the OS or the web view (its dev tools) takes before the page sees them.
const RESERVED: Record<string, true> = {
  "Alt+F4": true,
  "Alt+Tab": true,
  "Ctrl+Alt+Delete": true,
  F12: true,
  "Ctrl+Shift+I": true,
  "Ctrl+Shift+J": true,
  "Ctrl+Shift+C": true,
};

/** Why a scope cannot take this chord, or null. */
export function chordIssue(scope: Scope, c: Chord, mac = IS_MAC): Issue | null {
  if (RESERVED[chordText(c)] === true || (c.meta && !mac)) {
    return "reserved";
  }
  // A key that types needs a modifier, or typing would trigger the action. Outside the Redis
  // CLI's own input (where Enter, Tab and arrows are fine bare) only F keys may stand alone.
  const typing = c.key.length === 1 || c.key === "Space";
  const bareOk = scope === "redis" ? !typing : /^F\d+$/.test(c.key);
  return !(c.ctrl || c.alt || c.meta) && !bareOk ? "needsModifier" : null;
}

// ---- the keymap: defaults + overrides

export type Effective = Record<ActionId, Chord | null>;
/** Only what differs from the defaults: a chord, or `null` for "no shortcut". */
export type Overrides = Partial<Record<ActionId, string | null>>;

export const DEFAULTS = Object.fromEntries(
  ACTION_IDS.map((id) => {
    const chord = parseChord(ACTIONS[id].key);
    if (!chord) throw new Error(`Bad default chord for ${id}`);
    return [id, chord];
  }),
) as Record<ActionId, Chord>;

const isAction = (id: string): id is ActionId =>
  (ACTION_IDS as string[]).includes(id);

/** Keeps the entries of a stored value that name an action and hold a chord that scope accepts. */
export function parseOverrides(raw: unknown, mac = IS_MAC): Overrides {
  const out: Overrides = {};
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return out;
  for (const [id, value] of Object.entries(raw)) {
    if (!isAction(id)) continue;
    if (value === null) {
      out[id] = null;
      continue;
    }
    const chord = typeof value === "string" ? parseChord(value) : null;
    if (chord && !chordIssue(scopeOf(id), chord, mac))
      out[id] = chordText(chord);
  }
  return out;
}

export function effectiveOf(overrides: Overrides): Effective {
  return Object.fromEntries(
    ACTION_IDS.map((id) => {
      const o = overrides[id];
      return [
        id,
        o === undefined
          ? DEFAULTS[id]
          : o === null
            ? null
            : (parseChord(o) ?? DEFAULTS[id]),
      ];
    }),
  ) as Effective;
}

/** The action a chord triggers: the first scope in `scopes` (engine, then Common) that has one. */
export function actionFor(
  chord: Chord,
  scopes: readonly Scope[],
  eff: Effective,
): ActionId | null {
  for (const scope of scopes) {
    for (const id of idsOf(scope)) {
      if (sameChord(eff[id], chord)) return id;
    }
  }
  return null;
}

/**
 * The other actions `chord` would collide with if `id` took it: those of its own scope (which
 * cannot both work), and Common vs an engine (the engine's wins in that engine's tabs).
 */
export function conflicts(
  id: ActionId,
  chord: Chord,
  eff: Effective,
): ActionId[] {
  const scope = scopeOf(id);
  return ACTION_IDS.filter((other) => {
    const s = scopeOf(other);
    return (
      other !== id &&
      sameChord(eff[other], chord) &&
      (s === scope || s === "common" || scope === "common")
    );
  });
}

// ---- the store

const KEY = "dbique.keymap";

function load(): Overrides {
  try {
    return parseOverrides(JSON.parse(localStorage.getItem(KEY) ?? "null"));
  } catch {
    return {};
  }
}

let overrides = load();
let effective = effectiveOf(overrides);
const listeners = new Set<() => void>();

/** Calls `fn` when any binding changes; returns the unsubscribe. */
export const onKeymapChange = (fn: () => void) => {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
};

function commit(next: Overrides) {
  overrides = next;
  effective = effectiveOf(next);
  if (Object.keys(next).length > 0) {
    localStorage.setItem(KEY, JSON.stringify(next));
  } else {
    localStorage.removeItem(KEY);
  }
  for (const fn of listeners) fn();
}

/** Components that show a binding call this, to render again when it changes. */
export const useKeymap = () =>
  useSyncExternalStore(onKeymapChange, () => overrides);

export const currentKeymap = () => effective;
export const bindingOf = (id: ActionId) => effective[id];
export const isDefault = (id: ActionId) =>
  sameChord(effective[id], DEFAULTS[id]);

/** Sets bindings together (a swap is two); a chord equal to the default drops the override. */
export function setBindings(changes: [ActionId, Chord | null][]) {
  const next = { ...overrides };
  for (const [id, chord] of changes) {
    if (sameChord(chord, DEFAULTS[id])) delete next[id];
    else next[id] = chord && chordText(chord);
  }
  commit(next);
}

export function resetBindings(ids: readonly ActionId[]) {
  const next = { ...overrides };
  for (const id of ids) delete next[id];
  commit(next);
}

/** `Ctrl+Enter`, or "" when the action has no shortcut. */
export function keysOf(id: ActionId): string {
  const chord = effective[id];
  return chord ? formatChord(chord) : "";
}

/** A tooltip: the text, and the action's current shortcut in parentheses when it has one. */
export function tip(text: string, id: ActionId): string {
  const keys = keysOf(id);
  return keys ? `${text} (${keys})` : text;
}

/**
 * Whether a window-level shortcut may act on `e`: a key an editor or input already took
 * (`defaultPrevented`) is theirs, and not while a dialog is open or Settings/Help hide the
 * workspace (App's `.shell`).
 */
export const shortcutFree = (e: KeyboardEvent) =>
  !e.defaultPrevented &&
  !document.querySelector("dialog[open], .shell[hidden]");

/**
 * Whether a key press is the action `id` in a tab of `engine` (none: outside any engine's tab).
 * An engine's own action claims its chord first, so a Common action does not fire on it.
 */
export function pressed(e: KeyEvent, id: ActionId, engine?: Kind): boolean {
  const chord = chordOf(e);
  return (
    chord !== null &&
    actionFor(chord, engine ? [engine, "common"] : ["common"], effective) === id
  );
}

/** The action a key press triggers in a tab of `engine`, whichever scope it is in. */
export function actionOf(e: KeyEvent, engine?: Kind): ActionId | null {
  const chord = chordOf(e);
  return chord
    ? actionFor(chord, engine ? [engine, "common"] : ["common"], effective)
    : null;
}

/** Monaco's number for a chord (`KeyMod`/`KeyCode` of the `monaco` object); null for a key it lacks. */
export function monacoKeybinding(
  c: Chord,
  KeyMod: Record<string, number>,
  KeyCode: Record<string, number | string>,
): number | null {
  const code = KeyCode[BY_KEY.get(c.key.toLowerCase())?.monaco ?? ""];
  if (typeof code !== "number") return null;
  return (
    code |
    (c.ctrl ? KeyMod.CtrlCmd : 0) |
    (c.alt ? KeyMod.Alt : 0) |
    (c.shift ? KeyMod.Shift : 0) |
    (c.meta ? KeyMod.WinCtrl : 0)
  );
}
