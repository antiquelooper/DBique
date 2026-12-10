import { getCurrentWindow } from "@tauri-apps/api/window";
import { useSyncExternalStore } from "react";
import type { TextKey } from "./i18n";

export type ThemeChoice = "system" | "light" | "dark";

export const THEME_CHOICES: [ThemeChoice, TextKey][] = [
  ["system", "settings.themeSystem"],
  ["light", "settings.themeLight"],
  ["dark", "settings.themeDark"],
];

const STORAGE_KEY = "dbique.theme";
const osDark = matchMedia("(prefers-color-scheme: dark)");
const listeners = new Set<() => void>();

export const DEFAULT_THEME: ThemeChoice = "system";
const stored = localStorage.getItem(STORAGE_KEY);
let choice: ThemeChoice =
  stored === "light" || stored === "dark" ? stored : DEFAULT_THEME;

const isDark = () =>
  choice === "dark" || (choice === "system" && osDark.matches);

/**
 * `data-theme` on <html> is the one switch App.css keys its palette and color-scheme off
 * (index.html sets it before the first paint). It is written before listeners run so consumers
 * that read computed CSS, like the grid canvas, see the new colors.
 */
function apply() {
  document.documentElement.dataset.theme = isDark() ? "dark" : "light";
  for (const notify of listeners) notify();
}

osDark.addEventListener("change", apply);
apply();

// The window's own title bar takes a fixed choice too; `null` hands it back to the OS.
if (choice !== "system") void getCurrentWindow().setTheme(choice);

export function setTheme(next: ThemeChoice) {
  choice = next;
  localStorage.setItem(STORAGE_KEY, next);
  apply();
  void getCurrentWindow().setTheme(next === "system" ? null : next);
}

const subscribe = (notify: () => void) => {
  listeners.add(notify);
  return () => {
    listeners.delete(notify);
  };
};

export const useThemeChoice = () =>
  useSyncExternalStore(subscribe, () => choice);

/** Monaco and the canvas grid need the effective color scheme in JS; CSS handles everything else. */
export const useDark = () => useSyncExternalStore(subscribe, isDark);
