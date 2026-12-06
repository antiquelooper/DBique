import type { MongoPairs, MongoServerStatus } from "../../../lib/types";

// What the Server status cards compute from serverStatus. Pure functions of two
// samples, so they can be checked without a server.

export interface Sample {
  status: MongoServerStatus;
  /** Client clock, ms. */
  at: number;
}

/** Samples kept for the operations sparkline. */
export const HISTORY = 6;

/** Share of connections in use above which the card warns, and the share where it is critical. */
const CONNECTIONS_WARN = 80;
const CONNECTIONS_DANGER = 95;
/** WiredTiger starts evicting on application threads above these. */
const CACHE_USED_WARN = 95;
const CACHE_DIRTY_WARN = 20;
/** Operations waiting for a lock: any is worth a look, this many is a pile-up. */
const QUEUED_DANGER = 10;

export const pair = (pairs: MongoPairs, name: string) =>
  pairs.find(([k]) => k === name)?.[1];

/** Seconds between two samples; null when they cannot be compared (first sample, or the server restarted in between). */
export function interval(prev: Sample | null, now: Sample): number | null {
  if (!prev || prev.status.uptimeSecs > now.status.uptimeSecs) return null;
  const secs = (now.at - prev.at) / 1000;
  return secs > 0 ? secs : null;
}

/**
 * Growth per second of a counter since the server started. Between two comparable samples it is
 * the growth in between; otherwise the average since start, so a first sample is not blank.
 * Null when the server did not report it or the counter went down.
 */
export function perSecond(
  value: (status: MongoServerStatus) => number | undefined,
  prev: Sample | null,
  now: Sample,
): number | null {
  const after = value(now.status);
  if (after === undefined) return null;
  const secs = interval(prev, now);
  if (secs === null || !prev) {
    return now.status.uptimeSecs > 0 ? after / now.status.uptimeSecs : null;
  }
  const before = value(prev.status);
  return before === undefined || after < before
    ? null
    : (after - before) / secs;
}

/** Operations per second summed over every counter that has a rate; null if none has. */
export function totalOps(prev: Sample | null, now: Sample): number | null {
  const rates = now.status.opcounters.map(([name]) =>
    perSecond((s) => pair(s.opcounters, name), prev, now),
  );
  const known = rates.filter((r): r is number => r !== null);
  return known.length === 0 ? null : known.reduce((a, b) => a + b, 0);
}

/** The sparkline's values after `now`: the total rate of comparable samples, cleared by a restart. */
export function pushHistory(
  history: number[],
  prev: Sample | null,
  now: Sample,
): number[] {
  if (prev && prev.status.uptimeSecs > now.status.uptimeSecs) return [];
  if (interval(prev, now) === null) return history;
  const total = totalOps(prev, now);
  return total === null ? history : [...history, total].slice(-HISTORY);
}

/**
 * Average latency in milliseconds of one kind of operation (`reads`, `writes`, `commands`):
 * over the interval between two samples, or since start for a first one. Null when there was
 * no operation to average.
 */
export function latencyMs(
  name: string,
  prev: Sample | null,
  now: Sample,
): number | null {
  const find = (s: Sample | null) =>
    s?.status.opLatencies.find((l) => l.name === name);
  const after = find(now);
  if (!after) return null;
  const before = interval(prev, now) === null ? undefined : find(prev);
  const micros = after.micros - (before?.micros ?? 0);
  const ops = after.ops - (before?.ops ?? 0);
  return ops > 0 && micros >= 0 ? micros / ops / 1000 : null;
}

export type Level = "warn" | "danger";

export interface Connections {
  current: number;
  max: number;
  percent: number;
  active: number | null;
}

/** `max` is current + available: what the server will take in total. */
export function connections(status: MongoServerStatus): Connections | null {
  const current = pair(status.connections, "current");
  const available = pair(status.connections, "available");
  if (current === undefined || available === undefined) return null;
  const max = current + available;
  return {
    current,
    max,
    percent: max > 0 ? (current / max) * 100 : 0,
    active: pair(status.connections, "active") ?? null,
  };
}

export interface Cache {
  used: number;
  max: number;
  usedPercent: number;
  dirty: number;
  dirtyPercent: number;
}

export function cache(status: MongoServerStatus): Cache | null {
  const c = status.cache;
  if (!c || c.max <= 0) return null;
  return {
    used: c.used,
    max: c.max,
    usedPercent: (c.used / c.max) * 100,
    dirty: c.dirty,
    dirtyPercent: (c.dirty / c.max) * 100,
  };
}

/** Clients running operations right now. */
export const activeTotal = (status: MongoServerStatus) =>
  status.activeClients.reduce((sum, [, n]) => sum + n, 0);

/** Which cards need attention. */
export function levels(status: MongoServerStatus): {
  connections?: Level;
  cache?: Level;
  queues?: Level;
} {
  const conn = connections(status);
  const c = cache(status);
  // Operations waiting for a lock.
  const queued = status.queued.reduce((sum, [, n]) => sum + n, 0);
  let connection: Level | undefined;
  if (conn && conn.percent >= CONNECTIONS_DANGER) connection = "danger";
  else if (conn && conn.percent > CONNECTIONS_WARN) connection = "warn";
  return {
    connections: connection,
    cache:
      c &&
      (c.usedPercent > CACHE_USED_WARN || c.dirtyPercent > CACHE_DIRTY_WARN)
        ? "warn"
        : undefined,
    queues:
      queued >= QUEUED_DANGER ? "danger" : queued > 0 ? "warn" : undefined,
  };
}

/** `points` of an SVG polyline through `values`, scaled into `width` x `height`. */
export function sparkPoints(
  values: number[],
  width: number,
  height: number,
): string {
  const top = Math.max(...values, 1);
  const last = Math.max(values.length - 1, 1);
  return values
    .map(
      (v, i) =>
        `${((i / last) * width).toFixed(1)},${(height - 1 - (v / top) * (height - 2)).toFixed(1)}`,
    )
    .join(" ");
}
