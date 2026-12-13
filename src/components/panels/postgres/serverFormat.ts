// Text for the PostgreSQL server panels.
import type { PgBackend, PgSetting } from "../../../lib/types";
import { formatBytes } from "../../../lib/util";

/** Bytes in one unit of a memory setting (`pg_settings.unit`). */
const BYTES: Record<string, number> = {
  B: 1,
  kB: 1024,
  "8kB": 8192,
  MB: 1024 ** 2,
  GB: 1024 ** 3,
  TB: 1024 ** 4,
};

/** A setting as people read it: memory sizes in bytes ("128.0 MB"), other units after the value. */
export function settingText({ value, unit }: PgSetting): string {
  if (!unit) return value;
  const n = Number(value);
  const bytes = BYTES[unit];
  // -1 means "off" or "no limit" for the sizes that allow it: no unit after it.
  if (bytes !== undefined && Number.isFinite(n))
    return n < 0 ? value : formatBytes(n * bytes);
  return `${value} ${unit}`;
}

/** The text a settings search looks in: the name, the server's value and the value as shown. */
export function settingHaystack(s: PgSetting): string {
  return `${s.name}\n${s.value}\n${settingText(s)}`.toLowerCase();
}

/** Only client connections can be cancelled or ended: the rest are the server's own processes. */
export function isClient(b: PgBackend): boolean {
  return b.kind === "client backend";
}

/** When a query started, short: the time for today, with the date for an earlier day. */
export function startText(ms: number, now: number, loc: string): string {
  const d = new Date(ms);
  return d.toDateString() === new Date(now).toDateString()
    ? d.toLocaleTimeString(loc)
    : d.toLocaleString(loc);
}
