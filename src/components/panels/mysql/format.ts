// Number and size text shared by the MySQL panels and menus.
import { locale, t } from "../../../lib/i18n";

const UNITS = ["B", "KB", "MB", "GB", "TB"];

/** `1536` -> "1.5 KB". */
export function fmtBytes(n: number | null | undefined): string {
  if (n === null || n === undefined) return "–";
  let value = n;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit++;
  }
  return `${unit === 0 ? value : value.toFixed(value < 10 ? 2 : 1)} ${UNITS[unit]}`;
}

export function fmtNumber(n: number | null | undefined): string {
  return n === null || n === undefined ? "–" : n.toLocaleString(locale());
}

/** Seconds as "3d 4h 5m" (the two or three biggest units that are not zero). */
export function fmtDuration(secs: number): string {
  if (!Number.isFinite(secs)) return "–";
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = Math.floor(secs % 60);
  const parts = [
    d && t("panels.unit.d", { n: d }),
    (d || h) && t("panels.unit.h", { n: h }),
    (d || h || m) && t("panels.unit.m", { n: m }),
    !d && t("panels.unit.s", { n: s }),
  ].filter(Boolean);
  return parts.join(" ");
}
