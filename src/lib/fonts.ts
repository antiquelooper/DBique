import { type CSSProperties, useSyncExternalStore } from "react";
import { api } from "./api";

export const PANELS = ["ui", "sidebar", "editor", "results", "ai"] as const;
export type Panel = (typeof PANELS)[number];

/** What a pane gets: the app's one family and the size of its area. */
export interface PanelFont {
  /** Empty = default: the UI family for text, the stock monospace stack for code. */
  family: string;
  size: number;
}

/** One family for the whole app; only the sizes differ per area. */
export interface Fonts {
  family: string;
  sizes: Record<Panel, number>;
}

export const DEFAULT_SIZE = 13;
export const MIN_SIZE = 9;
export const MAX_SIZE = 32;

export const DEFAULT_FONTS: Fonts = {
  family: "",
  sizes: Object.fromEntries(PANELS.map((p) => [p, DEFAULT_SIZE])) as Record<
    Panel,
    number
  >,
};

export const panelFont = (fonts: Fonts, panel: Panel): PanelFont => ({
  family: fonts.family,
  size: fonts.sizes[panel],
});

let installed: Promise<string[]> | undefined;

/** Installed font families for the family field, read once per run; a failure is retried next time. */
export function installedFonts(): Promise<string[]> {
  installed ??= api.listFonts().catch(() => {
    installed = undefined;
    return [];
  });
  return installed;
}

const STORAGE_KEY = "dbique.fonts";

const isObj = (x: unknown): x is Record<string, unknown> =>
  typeof x === "object" && x !== null;

/** `x[name]` of anything stored: undefined unless `x` is an object. */
const field = (x: unknown, name: string): unknown =>
  isObj(x) ? x[name] : undefined;

const validSize = (size: unknown): size is number =>
  typeof size === "number" &&
  Number.isInteger(size) &&
  size >= MIN_SIZE &&
  size <= MAX_SIZE;

/**
 * Reads a stored value; anything invalid falls back to the default. Older versions kept a family
 * and size per panel (`{ ui: { family, size }, … }`): the Interface family becomes the single one.
 */
export function parseFonts(raw: unknown): Fonts {
  const legacy = isObj(field(raw, "ui"));
  const family = legacy
    ? field(field(raw, "ui"), "family")
    : field(raw, "family");
  return {
    family: typeof family === "string" ? family : "",
    sizes: Object.fromEntries(
      PANELS.map((p) => {
        const size = legacy
          ? field(field(raw, p), "size")
          : field(field(raw, "sizes"), p);
        return [p, validSize(size) ? size : DEFAULT_SIZE];
      }),
    ) as Record<Panel, number>,
  };
}

function readFonts(): Fonts {
  try {
    return parseFonts(JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null"));
  } catch {
    return DEFAULT_FONTS;
  }
}

let fonts = readFonts();
const listeners = new Set<() => void>();

const subscribe = (notify: () => void) => {
  listeners.add(notify);
  return () => {
    listeners.delete(notify);
  };
};

function setFonts(next: Fonts) {
  fonts = next;
  localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  for (const notify of listeners) notify();
}

/**
 * Font settings kept in localStorage, like the panel sizes. One shared value, so App
 * (which applies it) and the Settings screen (which edits it) always agree.
 */
export function useFonts() {
  return [useSyncExternalStore(subscribe, () => fonts), setFonts] as const;
}

/**
 * The typed name as a CSS family list: a single name is quoted (names may start with digits or
 * hold spaces), a comma list is taken as written. Blank = null.
 */
export function familyList(family: string): string | null {
  const name = family.trim();
  if (!name) return null;
  if (name.includes(",")) return name;
  return `"${name.replace(/["\\]/g, "")}"`;
}

const monospace = new Map<string, boolean>();
let canvas: CanvasRenderingContext2D | null | undefined;

/**
 * Whether a family has one advance width for every glyph, by measuring a narrow and a wide
 * letter: needs no list of known names and works for fonts installed later. A name that is not
 * installed measures as the fallback (proportional).
 */
export function isMonospace(family: string): boolean {
  const list = familyList(family);
  if (!list) return false;
  const known = monospace.get(list);
  if (known !== undefined) return known;
  canvas ??= document.createElement("canvas").getContext("2d");
  let mono = false;
  if (canvas) {
    canvas.font = `72px ${list}, sans-serif`;
    mono =
      Math.abs(
        canvas.measureText("iiiiiiii").width -
          canvas.measureText("MMMMMMMM").width,
      ) < 0.5;
  }
  monospace.set(list, mono);
  return mono;
}

/** Monospace families first, each group in the given order. */
export function groupFamilies(
  families: string[],
  mono: (family: string) => boolean = isMonospace,
): { mono: string[]; other: string[] } {
  const out: { mono: string[]; other: string[] } = { mono: [], other: [] };
  for (const f of families) out[mono(f) ? "mono" : "other"].push(f);
  return out;
}

/** Variables for App.css's per-panel rules; the editor is styled through Monaco. */
export function fontVars(fonts: Fonts): CSSProperties {
  const vars: Record<string, string> = {};
  const list = familyList(fonts.family);
  // App.css reads one family variable per panel root (inherited values are already computed), so each gets the same one.
  for (const p of ["ui", "sidebar", "results", "ai"] as const) {
    vars[`--fs-${p}`] = `${fonts.sizes[p]}px`;
    if (list) {
      // Fallbacks keep a missing font from dropping to the browser's serif default.
      vars[`--ff-${p}`] = `${list}, var(--font-ui-base)`;
      vars[`--ffm-${p}`] = `${list}, var(--font-mono-base)`;
    }
  }
  return vars as CSSProperties;
}
