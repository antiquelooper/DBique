import { useSyncExternalStore } from "react";

/**
 * Palette tokens Settings > Colors can override: App.css variables without the `--`.
 * Solid colors only; the translucent tints that go with them are derived (`--accent-soft`) or
 * follow by reference in App.css (`--bg-alt`).
 */
export const COLOR_TOKENS = [
  "text",
  "muted",
  "faint",
  "bg",
  "panel",
  "hover",
  "border",
  "accent",
  "accent-fill",
] as const;
export type ColorToken = (typeof COLOR_TOKENS)[number];

export const SCHEMES = ["light", "dark"] as const;
export type Scheme = (typeof SCHEMES)[number];

/** Overrides per theme; a token left out keeps App.css's value. */
export type Colors = Record<Scheme, Partial<Record<ColorToken, string>>>;

export const NO_COLORS: Colors = { light: {}, dark: {} };

const HEX = /^#[0-9a-f]{6}$/i;

// Strength of App.css's own accent tint, so a custom accent gets the same weight of tint.
const SOFT: Record<Scheme, number> = { light: 12, dark: 22 };

const isObj = (x: unknown): x is Record<string, unknown> =>
  typeof x === "object" && x !== null;

/** Reads a stored value: unknown tokens and anything but `#rrggbb` are dropped. */
export function parseColors(raw: unknown): Colors {
  const out: Colors = { light: {}, dark: {} };
  for (const s of SCHEMES) {
    const side = isObj(raw) ? raw[s] : undefined;
    if (!isObj(side)) continue;
    for (const k of COLOR_TOKENS) {
      const v = side[k];
      if (typeof v === "string" && HEX.test(v)) out[s][k] = v.toLowerCase();
    }
  }
  return out;
}

/**
 * The overrides as one rule per theme. `html:root[data-theme=…]` outranks App.css's `:root` and
 * `:root[data-theme="dark"]` wherever the stylesheet lands, and switching themes needs no JS.
 */
export function colorsCss(colors: Colors): string {
  return SCHEMES.flatMap((s) => {
    const side = colors[s];
    const decls = COLOR_TOKENS.flatMap((k) => {
      const v = side[k];
      return v ? [`--${k}: ${v};`] : [];
    });
    if (side.accent)
      decls.push(
        `--accent-soft: color-mix(in srgb, ${side.accent} ${SOFT[s]}%, transparent);`,
      );
    return decls.length > 0
      ? [`html:root[data-theme="${s}"] { ${decls.join(" ")} }`]
      : [];
  }).join("\n");
}

const STORAGE_KEY = "dbique.colors";
const listeners = new Set<() => void>();
let colors: Colors | null = null;
let style: HTMLStyleElement | null = null;

function read(): Colors {
  try {
    return parseColors(JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null"));
  } catch {
    return NO_COLORS;
  }
}

/** The stored overrides, read on first use. */
export const currentColors = (): Colors => {
  colors ??= read();
  return colors;
};

function apply() {
  if (!style) {
    style = document.createElement("style");
    style.id = "dbique-colors";
    document.head.append(style);
  }
  style.textContent = colorsCss(currentColors());
}

/**
 * Applies the stored overrides; main.tsx calls it before the first render.
 * shortcut: index.html does not mirror this before the first paint (as it does the theme), so a
 * custom background shows one frame late on startup; mirror it there if that frame is noticed.
 */
export const loadColors = apply;

/** Written before listeners run, so the grid canvas and Monaco read the new values from CSS. */
function setColors(next: Colors) {
  colors = next;
  localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  apply();
  for (const notify of listeners) notify();
}

export const subscribeColors = (notify: () => void) => {
  listeners.add(notify);
  return () => {
    listeners.delete(notify);
  };
};

export function useColors() {
  return [
    useSyncExternalStore(subscribeColors, currentColors),
    setColors,
  ] as const;
}

let defaults: Record<Scheme, Record<ColorToken, string>> | null = null;

/**
 * App.css's own value of every token in both themes, read from the stylesheet with the overrides
 * off instead of copied here. Flipping `data-theme` and back is synchronous: nothing paints between.
 */
export function defaultColors(): Record<Scheme, Record<ColorToken, string>> {
  if (defaults) return defaults;
  const root = document.documentElement;
  const theme = root.dataset.theme;
  if (style) style.disabled = true;
  const of = (s: Scheme) => {
    root.dataset.theme = s;
    const css = getComputedStyle(root);
    return Object.fromEntries(
      COLOR_TOKENS.map((k) => [k, css.getPropertyValue(`--${k}`).trim()]),
    ) as Record<ColorToken, string>;
  };
  defaults = { light: of("light"), dark: of("dark") };
  root.dataset.theme = theme;
  if (style) style.disabled = false;
  return defaults;
}
