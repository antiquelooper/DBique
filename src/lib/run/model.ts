import type {
  AppError,
  Notice,
  Paging,
  QueryResult,
  ScriptResult,
  StatementOutcome,
} from "../types";

/** `Run.shown` when the Log tab is shown instead of a result. */
export const LOG = -1;

/** One statement of a run, as the Log tab lists it. */
export interface LogEntry {
  sql: string;
  /** `skipped`: the run stopped before it (an error, or Stop). */
  status: StatementOutcome["status"] | "skipped";
  elapsedMs: number;
  /** Rows a row-returning statement returned. */
  rows: number | null;
  affected: number | null;
  error?: AppError;
  /** PostgreSQL: what the server reported while it ran. Absent: nothing. */
  notices?: Notice[];
  /** PostgreSQL: how many more notices came past those in `notices`. Absent: none. */
  noticesDropped?: number;
  /** Index into `Run.sets` of the result it opened; absent: it opened none. */
  set?: number;
}

/** One shown result: a result tab, or the only result of a single statement. */
export interface ResultSet {
  /** Index of its statement in `Run.log`. */
  statement: number;
  sql: string;
  result: QueryResult;
  /** All rows, once known (the last page, or Count): outlives page changes. */
  total?: number;
  /** MongoDB: `total` is an estimate or a lower bound; absent: exact. */
  totalKind?: Paging["totalKind"];
  /** The database it ran in, for its next page and Count: the script may have moved on with `use`. */
  db?: string | null;
  /** PostgreSQL: the schema that went first in `search_path` when it ran, for its next page and Count. */
  schema?: string | null;
  /** It needs the session of the script that made it: no other page, Count or Export can reproduce it. */
  sessionBound?: boolean;
  /** MySQL: the tab's kept session made it, so only that session can reproduce it (`sessionOver`). */
  kept?: boolean;
}

/** What a query tab shows: the outcome of its last run. */
export interface Run {
  running: boolean;
  /** Names the run for Stop while `running`. */
  requestId?: string;
  /** More than one statement was run: result tabs and the log show. */
  multi: boolean;
  log: LogEntry[];
  /**
   * The results kept. A single statement keeps its result whatever it is; a script keeps the
   * statements that returned rows (up to the server's cap).
   */
  sets: ResultSet[];
  /** Index into `sets`, or `LOG`. */
  shown: number;
  /** The run failed as a whole, or its only statement did: shown as the error box. */
  error?: AppError;
  /** Stop ended it. */
  cancelled?: boolean;
  /** SQLite or PostgreSQL rolled back a transaction the script left open (or that a failed or stopped statement ended). */
  rolledBack?: boolean;
  /** The tab's kept connection is gone (lost, closed, or ended by PostgreSQL's Stop), so what it carried is too. */
  lost?: boolean;
}

export const IDLE: Run = {
  running: false,
  multi: false,
  log: [],
  sets: [],
  shown: 0,
};

/** A single statement's outcome, as the run to show. */
export function singleRun(
  sql: string,
  outcome: { result?: QueryResult; error?: AppError },
): Run {
  const { result, error } = outcome;
  return {
    ...IDLE,
    log: [
      {
        sql,
        status: error ? "error" : "ok",
        elapsedMs: result?.elapsedMs ?? 0,
        rows: result && result.columns.length > 0 ? result.rows.length : null,
        affected: result?.affected ?? null,
        error,
        set: result ? 0 : undefined,
      },
    ],
    sets: result ? [{ statement: 0, sql, result }] : [],
    error,
  };
}

/** The run that `statements` made, from what the engine returned. */
export function buildRun(statements: string[], res: ScriptResult): Run {
  // A statement's notices show in the log, which only a run with result tabs has.
  const multi =
    statements.length > 1 || res.outcomes.some((o) => o.notices?.length);
  const sets: ResultSet[] = [];
  const log = statements.map((sql, i): LogEntry => {
    const o = res.outcomes[i];
    if (!o) {
      return {
        sql,
        status: "skipped",
        elapsedMs: 0,
        rows: null,
        affected: null,
      };
    }
    const entry: LogEntry = {
      sql,
      status: o.status,
      elapsedMs: o.elapsedMs,
      rows: o.result && o.result.columns.length > 0 ? o.rows : null,
      affected: o.result?.affected ?? null,
      error: o.error ?? undefined,
    };
    if (o.notices?.length) entry.notices = o.notices;
    if (o.noticesDropped) entry.noticesDropped = o.noticesDropped;
    const keeps =
      o.result && !o.dropped && (!multi || o.result.columns.length > 0);
    if (o.result && keeps) {
      entry.set = sets.length;
      sets.push({
        statement: i,
        sql,
        result: o.result,
        total: atLeastSeen(
          o.result,
          o.result.paging?.total ?? undefined,
          o.result.paging?.totalKind,
        ),
        totalKind: o.result.paging?.totalKind,
      });
    }
    return entry;
  });
  const failed = log.some((e) => e.status === "error");
  return {
    ...IDLE,
    multi,
    log,
    sets,
    // A script that went wrong, was stopped or lost its open transaction opens on its log, where the reason is.
    shown:
      multi &&
      (failed ||
        res.cancelled ||
        res.rolledBack ||
        res.lost ||
        sets.length === 0)
        ? LOG
        : 0,
    error: multi ? undefined : log[0]?.error,
    cancelled: res.cancelled || undefined,
    rolledBack: res.rolledBack || undefined,
    lost: res.lost || undefined,
  };
}

/** `run` once the kept session that made its results is gone: nothing says which of them read its variables or temporary tables, so none is read again. */
export function sessionOver(run: Run): Run {
  return {
    ...run,
    sets: run.sets.map((s) =>
      s.kept ? { ...s, kept: undefined, sessionBound: true } : s,
    ),
  };
}

/** `run` with result set `index` replaced by a fetched page of it; the others stay. */
export function withPage(run: Run, index: number, result: QueryResult): Run {
  return {
    ...run,
    sets: run.sets.map((s, i) => {
      if (i !== index) return s;
      // The kind belongs to the total it came with.
      const totalKind =
        result.paging?.total != null ? result.paging.totalKind : s.totalKind;
      return {
        ...s,
        result,
        total: atLeastSeen(result, result.paging?.total ?? s.total, totalKind),
        totalKind,
      };
    }),
  };
}

/**
 * A count that gave up (`atLeast`) is only a lower bound: raise it to the documents
 * seen up to this page, plus the one fetched to know another page exists.
 */
function atLeastSeen(
  result: QueryResult,
  total: number | undefined,
  kind: Paging["totalKind"],
): number | undefined {
  const p = result.paging;
  if (kind !== "atLeast" || total === undefined || !p) return total;
  const shown = result.documents?.length ?? result.rows.length;
  return Math.max(total, p.page * p.pageSize + shown + (p.hasMore ? 1 : 0));
}

/** `run` with the total of result set `index` known. */
export function withTotal(run: Run, index: number, total: number): Run {
  return {
    ...run,
    sets: run.sets.map((s, i) =>
      i === index ? { ...s, total, totalKind: undefined } : s,
    ),
  };
}
