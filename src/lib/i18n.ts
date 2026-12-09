import { useSyncExternalStore } from "react";
import { DICTIONARIES } from "../locales";

/**
 * UI language. Texts live in `src/locales/<area>.ts`, one module per area so
 * parallel work does not edit one shared file; `src/locales/index.ts` lists them. Each module
 * exports `en` and `ko`, and `ko` is typed as `Record<keyof typeof en, string>`, so tsc
 * (`pnpm check`) fails when a key is missing on either side.
 *
 * Components call `useT()` so they re-render when the language changes; code that runs on an
 * event (menu builders, notices) can call `t()` directly.
 */
export type Lang = "en" | "ko";

export const LANGS: [Lang, string][] = [
  ["en", "English"],
  ["ko", "한국어"],
];

// Distributes over the areas, so the result is every key of every area.
type KeysOf<A> = A extends { en: infer E } ? keyof E : never;
export type TextKey = KeysOf<(typeof DICTIONARIES)[number]> & string;

/**
 * Text that is kept, then shown later: a key with params follows the language at the time it is
 * shown (a stored tab title after a language switch); a plain string is a name and stays as is.
 */
export type Label =
  | string
  | { key: TextKey; params?: Record<string, string | number> };

const TABLES: Record<Lang, Record<string, string>> = {
  en: Object.assign({}, ...DICTIONARIES.map((d) => d.en)),
  ko: Object.assign({}, ...DICTIONARIES.map((d) => d.ko)),
};

const STORAGE_KEY = "dbique.language";
const listeners = new Set<() => void>();
export const DEFAULT_LANG: Lang = "en";
let lang: Lang =
  localStorage.getItem(STORAGE_KEY) === "ko" ? "ko" : DEFAULT_LANG;
document.documentElement.lang = lang;

export function setLang(next: Lang) {
  lang = next;
  localStorage.setItem(STORAGE_KEY, next);
  document.documentElement.lang = next;
  for (const notify of listeners) notify();
}

export const currentLang = () => lang;

/** BCP 47 tag for `Intl` (dates, numbers). */
export const locale = () => (lang === "ko" ? "ko-KR" : "en-US");

/**
 * `{name}` placeholders are replaced from `params`; a key missing in Korean falls back to English.
 * When `params.n` is 1 and `<key>One` exists, that text is used, so English counts read "1 row".
 */
export function t(
  key: TextKey,
  params?: Record<string, string | number>,
): string {
  const one =
    params && String(params.n) === "1" && `${key}One` in TABLES.en
      ? `${key}One`
      : key;
  let text = TABLES[lang][one] ?? TABLES.en[one] ?? key;
  if (params) {
    text = text.replace(/\{(\w+)\}/g, (m, name: string) =>
      name in params ? String(params[name]) : m,
    );
  }
  return text;
}

export const labelText = (l: Label): string =>
  typeof l === "string" ? l : t(l.key, l.params);

const subscribe = (notify: () => void) => {
  listeners.add(notify);
  return () => {
    listeners.delete(notify);
  };
};

export const useLang = () => useSyncExternalStore(subscribe, currentLang);

/** `t` for components: re-renders the component when the language changes. */
export function useT(): typeof t {
  useLang();
  return t;
}
