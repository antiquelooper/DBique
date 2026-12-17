import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../../../lib/api";
import { locale, t } from "../../../lib/i18n";
import type {
  AppError,
  StreamLine,
  StreamStart,
  StreamStop,
} from "../../../lib/types";
import { toAppError } from "../../../lib/util";

function reasonText(reason: StreamStop): string {
  switch (reason.kind) {
    case "timeLimit":
      return t("panels.stream.timeLimit", { n: reason.seconds });
    case "lineLimit":
      return t("panels.stream.lineLimit", {
        n: reason.lines.toLocaleString(locale()),
      });
    case "idle":
      return t("panels.stream.idle");
    case "serverClosed":
      return t("panels.stream.serverClosed");
    default:
      return t("panels.stream.stopped");
  }
}

/** How often a running stream is read; the backend stops one that is not read for 15 s. */
const POLL_MS = 500;

export interface StreamView<L = StreamLine> {
  /** The newest `keep` lines. */
  lines: L[];
  /** Every line that came in since the start, including the ones dropped from `lines`. */
  total: number;
  running: boolean;
  /** Why it ended, once it ran. */
  stopped: string | null;
  error: AppError | null;
  /** The caps of the current or last run. */
  limits: StreamStart | null;
  start: (begin: () => Promise<StreamStart>) => Promise<void>;
  stop: () => void;
}

/** How a backend stream is read and stopped: Redis's by default, PostgreSQL's LISTEN with its own. */
export interface StreamIo<L> {
  poll: (
    stream: string,
    since: number,
  ) => Promise<{ lines: L[]; next: number; stopped: StreamStop | null }>;
  stop: (stream: string) => Promise<void>;
}

const REDIS_IO: StreamIo<StreamLine> = {
  poll: api.redisStreamPoll,
  stop: api.redisStreamStop,
};

/** Redis's SUBSCRIBE and MONITOR. */
export function useStream(
  active: boolean,
  keep: number,
  hiddenReason: string,
): StreamView {
  return useStreamOf(active, keep, hiddenReason, REDIS_IO);
}

/**
 * Runs a backend stream (SUBSCRIBE, MONITOR, LISTEN) and reads it every 500 ms. The stream ends
 * when the backend's caps hit, on `stop`, when the tab is hidden (`active` false: no background
 * connections) and when the panel closes. `io` must be the same object on every render.
 */
export function useStreamOf<L extends { seq: number }>(
  active: boolean,
  keep: number,
  hiddenReason: string,
  io: StreamIo<L>,
): StreamView<L> {
  const [lines, setLines] = useState<L[]>([]);
  const [total, setTotal] = useState(0);
  const [running, setRunning] = useState(false);
  const [stopped, setStopped] = useState<string | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [limits, setLimits] = useState<StreamStart | null>(null);
  // The stream being read. A new run replaces it; the old read loop sees that and quits.
  const current = useRef<{ id: string; run: number } | null>(null);
  const runs = useRef(0);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  /** Ends the current stream, if any, and tells the backend to close its connection. */
  const halt = useCallback(
    (reason: string) => {
      clearTimeout(timer.current);
      // A start still waiting for the backend sees this and stops what it gets.
      runs.current++;
      const c = current.current;
      current.current = null;
      if (!c) return;
      setRunning(false);
      setStopped(reason);
      io.stop(c.id).catch(() => {});
    },
    [io],
  );

  const start = useCallback(
    async (begin: () => Promise<StreamStart>) => {
      halt(t("panels.stream.restarted"));
      setError(null);
      setLines([]);
      setTotal(0);
      setStopped(null);
      const run = ++runs.current;
      let started: StreamStart;
      try {
        started = await begin();
      } catch (e) {
        if (runs.current === run) setError(toAppError(e));
        return;
      }
      // Stopped, hidden, closed or started again while it was opening.
      if (runs.current !== run) {
        io.stop(started.stream).catch(() => {});
        return;
      }
      current.current = { id: started.stream, run };
      setLimits(started);
      setRunning(true);
      let since = 0;
      const tick = async () => {
        try {
          const poll = await io.poll(started.stream, since);
          if (current.current?.run !== run) return;
          since = poll.next;
          setTotal(poll.next);
          if (poll.lines.length > 0) {
            setLines((prev) => {
              const all = prev.concat(poll.lines);
              return all.length > keep ? all.slice(all.length - keep) : all;
            });
          }
          if (poll.stopped !== null) {
            halt(reasonText(poll.stopped));
            return;
          }
        } catch (e) {
          if (current.current?.run !== run) return;
          const err = toAppError(e);
          // "notFound": the backend already ended it (e.g. after it stopped itself).
          if (err.kind !== "notFound") setError(err);
          halt(
            err.kind === "notFound"
              ? t("panels.stream.stopped")
              : t("panels.stream.lost"),
          );
          return;
        }
        timer.current = setTimeout(tick, POLL_MS);
      };
      tick();
    },
    [halt, io, keep],
  );

  useEffect(() => {
    if (!active) halt(hiddenReason);
  }, [active, halt, hiddenReason]);
  useEffect(() => () => halt(t("panels.stream.closed")), [halt]);

  return {
    lines,
    total,
    running,
    stopped,
    error,
    limits,
    start,
    stop: () => halt(t("panels.stream.stopped")),
  };
}
