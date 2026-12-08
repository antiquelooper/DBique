import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../../../lib/api";
import { t } from "../../../lib/i18n";
import type { AppError, StreamLine, StreamStart } from "../../../lib/types";
import { toAppError } from "../../../lib/util";

/** The backend words its stop reasons in English; show the known ones in the UI language. */
function reasonText(reason: string): string {
  const time = /^Time limit of (\d+) s reached$/.exec(reason);
  if (time) return t("panels.stream.timeLimit", { n: time[1] });
  const lines = /^Line limit of (\d+) reached$/.exec(reason);
  if (lines) return t("panels.stream.lineLimit", { n: lines[1] });
  if (reason === "Stopped") return t("panels.stream.stopped");
  if (reason.startsWith("Stopped because nothing was reading it"))
    return t("panels.stream.idle");
  return reason;
}

/** How often a running stream is read; the backend stops one that is not read for 15 s. */
const POLL_MS = 500;

export interface StreamView {
  /** The newest `keep` lines. */
  lines: StreamLine[];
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

/**
 * Runs a backend stream (SUBSCRIBE, MONITOR) and reads it every 500 ms. The stream ends when
 * the backend's caps hit, on `stop`, when the tab is hidden (`active` false: no background
 * connections) and when the panel closes.
 */
export function useStream(
  active: boolean,
  keep: number,
  hiddenReason: string,
): StreamView {
  const [lines, setLines] = useState<StreamLine[]>([]);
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
  const halt = useCallback((reason: string) => {
    clearTimeout(timer.current);
    // A start still waiting for the backend sees this and stops what it gets.
    runs.current++;
    const c = current.current;
    current.current = null;
    if (!c) return;
    setRunning(false);
    setStopped(reasonText(reason));
    api.redisStreamStop(c.id).catch(() => {});
  }, []);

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
        api.redisStreamStop(started.stream).catch(() => {});
        return;
      }
      current.current = { id: started.stream, run };
      setLimits(started);
      setRunning(true);
      let since = 0;
      const tick = async () => {
        try {
          const poll = await api.redisStreamPoll(started.stream, since);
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
            halt(poll.stopped);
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
    [halt, keep],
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
