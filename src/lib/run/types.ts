import type { ScriptOptions, ScriptResult } from "../types";

/** A span of the editor text: UTF-16 offsets (Monaco's), `end` exclusive. */
export interface Range {
  start: number;
  end: number;
}

/** Where a run goes: a connection and the database it runs in. */
export interface RunTarget {
  connId: string;
  db: string | null;
  /** PostgreSQL: the tab's default schema, put first in `search_path` for the run. */
  schema?: string | null;
  /** The id of the tab whose kept session the run uses. */
  keep?: string | null;
  /** That tab used the session before (it is open, or holds a transaction), so finding it gone is a loss. */
  resumed?: boolean;
}

/** What ends a tab's kept session: the connection a tab keeps when its Keep session toggle is on. */
export interface SessionEnds {
  /** Closes the connection the tab keeps, rolling back what it had open. */
  end: (connId: string, tabId: string) => Promise<void>;
  /** COMMIT (`true`) or ROLLBACK on it; whether a transaction is still open. */
  finish: (connId: string, tabId: string, commit: boolean) => Promise<boolean>;
}

/**
 * What one engine does when the user runs the editor's text. The
 * workspace asks the runner of the tab's connection for everything engine specific: which text is
 * one statement, how to run statements, explain, count, stop: `mysql.ts`, `postgres.ts`, `sqlite.ts`, `mongo.ts`, and
 * `redis.ts` (one command per line, run by the Redis CLI).
 */
export interface EngineRunner {
  /**
   * The editor text is a script of statements. False: the whole text is one command, so Run all,
   * Continue on errors, Explain and the highlight of the current statement do not apply.
   */
  scripts: boolean;
  /**
   * The statement the caret at `offset` belongs to (what Ctrl+Enter runs); `null` when the text
   * holds none. The caret in the blank space after a statement still means that statement.
   */
  statementAt(text: string, offset: number): Range | null;
  /**
   * Every statement of the text, in order (what Run all runs). `delimiter`: the statement
   * delimiter in force at the text's start, for engines that have `delimiterAt`.
   */
  split(text: string, delimiter?: string): Range[];
  /** The statement delimiter in force at `offset` (MySQL's `DELIMITER` lines), so a selection splits as it would in the whole text. Absent: the engine has none. */
  delimiterAt?: (text: string, offset: number) => string;
  /** Whether the result of `statements[index]` needs the session its script ran in (variables, temporary tables), so another page, Count and Export could not reproduce it. Absent: never. */
  sessionBound?: (statements: string[], index: number) => boolean;
  /** The text that explains `statement`, or `null` when it cannot be explained. Absent: no explain. */
  explain?: (statement: string) => string | null;
  /** The text that runs `statement` and shows the plan it took, or `null` when it does more than read. Absent: no such button. */
  analyze?: (statement: string) => string | null;
  /**
   * The database `statement` switches the session to when it succeeds (MySQL `USE db`): what runs
   * after it runs there, and the tab goes on in it. Absent: the engine reports it (MongoDB).
   */
  selects?: (statement: string) => string | null;
  /**
   * Runs the statements in order. A script shares one connection where the engine pins one, and
   * a failed statement is an outcome, not a rejection; the promise rejects only when nothing ran
   * (no connection). `requestId` names the run for `cancel`. Row-returning statements come back
   * as pages of `options.pageSize` rows when the engine can page (`result.paging`). Absent: the
   * engine runs through its own view (the Redis CLI).
   */
  run?: (
    target: RunTarget,
    requestId: string,
    statements: string[],
    options: ScriptOptions,
  ) => Promise<ScriptResult>;
  /** Stops the run `requestId`. Absent: it cannot be stopped, so there is no Stop button. */
  cancel?: (connId: string, requestId: string) => Promise<unknown>;
  /** All rows a paged statement returns, for the result's Count. Absent: no Count button. */
  count?: (target: RunTarget, statement: string) => Promise<number>;
  /** A tab can keep its session (`RunTarget.keep`). Absent: no Keep session toggle. */
  session?: SessionEnds;
}
