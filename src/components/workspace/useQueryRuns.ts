// Runs in query tabs: what Run takes from the editor, the run itself, Stop, and paging,
// counting and switching its results.
import type { editor } from "monaco-editor/editor";
import { type RefObject, useRef } from "react";
import { invalidateSchema } from "../../lib/complete/cache";
import { changesSchema } from "../../lib/complete/ddl";
import { historyEntries, recordHistory } from "../../lib/history";
import type { Host } from "../../lib/host";
import { t } from "../../lib/i18n";
import { confirmWrite } from "../../lib/protect";
import { requestCli } from "../../lib/redisCli/store";
import { type EngineRunner, type Range, RUNNERS } from "../../lib/run";
import {
  buildRun,
  IDLE,
  type Run,
  singleRun,
  withPage,
  withTotal,
} from "../../lib/run/model";
import {
  connOf,
  find,
  moveDb,
  patchQuery,
  type QueryTab,
  recentQuery,
  type State,
  show,
} from "../../lib/tabsStore";
import type { AppError, Connection, QueryResult } from "../../lib/types";
import { redisDb, toAppError } from "../../lib/util";

/** The text of each statement `runner` finds in `text`. */
const slices = (text: string, runner: EngineRunner, delimiter?: string) =>
  runner.split(text, delimiter).map((r: Range) => text.slice(r.start, r.end));

/** The run commands of the workspace's query tabs; `running` holds the tabs with a request out. */
export function useQueryRuns({
  live,
  update,
  editors,
  dirty,
  connById,
  openQuery,
  continueOnError,
  pageSize,
  host,
}: {
  /** The newest tab state. */
  live: RefObject<State>;
  update: (change: (s: State) => State) => void;
  editors: RefObject<Map<string, editor.IStandaloneCodeEditor>>;
  /** Query tabs whose result has unapplied edits. */
  dirty: RefObject<Set<string>>;
  connById: (id: string) => Connection | undefined;
  openQuery: (connId: string, queryDb?: string) => QueryTab;
  continueOnError: boolean;
  pageSize: number;
  host: Host;
}) {
  const running = useRef(new Set<string>());

  /** Unapplied result edits would be lost: ask first. Tabs without any just go ahead. */
  const discardOk = async (tabId: string, action: string) =>
    !dirty.current.has(tabId) ||
    host.confirm({
      title: t("run.discardTitle"),
      message: t("run.discardMessage"),
      confirmLabel: action,
    });

  /** Stops what a tab runs, if it runs and the engine can stop it. */
  const stop = async (tabId: string) => {
    const tab = find(live.current, tabId);
    const c = tab?.kind === "query" ? connById(tab.connId) : undefined;
    const requestId = tab?.kind === "query" ? tab.run.requestId : undefined;
    if (!c || !requestId) return;
    try {
      await RUNNERS[c.kind].cancel?.(c.id, requestId);
    } catch (e) {
      host.notify(toAppError(e).message, "error");
    }
  };

  /** The tab's connection and its engine's runner. */
  const runnerFor = (tab: QueryTab) => {
    const c = connById(tab.connId);
    return c ? { c, runner: RUNNERS[c.kind] } : null;
  };

  /** Starts a fresh run of `statements` in a tab. */
  const runStatements = async (tabId: string, statements: string[]) => {
    const current = find(live.current, tabId);
    if (
      current?.kind !== "query" ||
      running.current.has(tabId) ||
      statements.length === 0
    ) {
      return;
    }
    if (!(await discardOk(tabId, t("run.discardRun")))) return;
    // A production connection asks before a write.
    const owner = connById(current.connId);
    if (owner && !(await confirmWrite(host, owner, statements))) return;
    // The tab may have changed while the question was open.
    const tab = find(live.current, tabId);
    if (tab?.kind !== "query" || running.current.has(tabId)) return;
    const target = runnerFor(tab);
    if (!target) return;
    const { c, runner } = target;
    if (!runner.run) return;
    const requestId = crypto.randomUUID();
    running.current.add(tabId);
    update((s) =>
      patchQuery(s, tabId, { run: { ...tab.run, running: true, requestId } }),
    );
    let run: Run;
    const startedAt = Date.now();
    // `use <db>`: the tab goes on in that database.
    let moved: string | undefined;
    try {
      const res = await runner.run(
        { connId: c.id, db: tab.db ?? c.database ?? null },
        requestId,
        statements,
        { continueOnError, pageSize, page: 0 },
      );
      // Where each statement ran: MongoDB reports a `use`, MySQL's is read from its text.
      const dbs = [tab.db ?? c.database ?? null];
      res.outcomes.forEach((o, i) => {
        const used = o.status === "ok" ? runner.selects?.(statements[i]) : null;
        dbs.push(o.result?.mongo?.select ?? used ?? dbs[i]);
      });
      // What ran goes to the history and, if it changed the schema, out of the completion cache.
      recordHistory(c.id, historyEntries(statements, res, startedAt, dbs));
      if (statements.some((s) => changesSchema(c.kind, s))) {
        invalidateSchema(c.id);
      }
      run = buildRun(statements, res);
      run.sets = run.sets.map((set) => ({
        ...set,
        db: dbs[set.statement],
        sessionBound: runner.sessionBound?.(statements, set.statement),
      }));
      const last = dbs[dbs.length - 1];
      if (last && last !== dbs[0]) moved = last;
    } catch (e) {
      // Nothing ran (no connection, no such database).
      run = { ...IDLE, error: toAppError(e) };
    }
    running.current.delete(tabId);
    update((s) => {
      const ran = patchQuery(s, tabId, { run });
      return moved ? moveDb(ran, tabId, moved) : ran;
    });
  };

  /** Runs text the app built (a starter query, a menu's follow-up), statement by statement. */
  const runQuery = (tabId: string, query: string) => {
    const tab = find(live.current, tabId);
    const target = tab?.kind === "query" ? runnerFor(tab) : null;
    if (!target) return;
    // The Redis CLI runs it, as if it was typed.
    if (target.c.kind === "redis") {
      requestCli(tabId, { kind: "run", text: query });
    } else {
      runStatements(tabId, slices(query, target.runner));
    }
  };

  /** What Run takes from a tab's editor: the selection's statements; else every statement (`all`); else the one under the caret. */
  const editorStatements = (tabId: string, all: boolean): string[] => {
    const tab = find(live.current, tabId);
    const ed = editors.current.get(tabId);
    const model = ed?.getModel();
    const target = tab?.kind === "query" ? runnerFor(tab) : null;
    if (!ed || !model || !target) return [];
    const { runner } = target;
    const selection = ed.getSelection();
    const text = model.getValue();
    if (selection && !selection.isEmpty()) {
      // A DELIMITER line above the selection still applies to it.
      const from = model.getOffsetAt(selection.getStartPosition());
      return slices(
        model.getValueInRange(selection),
        runner,
        runner.delimiterAt?.(text, from),
      );
    }
    if (all) return slices(text, runner);
    const caret = ed.getPosition();
    const at = runner.statementAt(text, caret ? model.getOffsetAt(caret) : 0);
    return at ? [text.slice(at.start, at.end)] : [];
  };

  const execute = (tabId: string) =>
    runStatements(tabId, editorStatements(tabId, false));
  const executeAll = (tabId: string) =>
    runStatements(tabId, editorStatements(tabId, true));

  /** Runs the explanation of the statement under the caret (or the one selected). */
  const explain = (tabId: string) => {
    const tab = find(live.current, tabId);
    const target = tab?.kind === "query" ? runnerFor(tab) : null;
    const runner = target?.runner;
    if (!runner?.explain) return;
    const statements = editorStatements(tabId, false);
    const explained =
      statements.length === 1 ? runner.explain(statements[0]) : null;
    if (explained) runStatements(tabId, [explained]);
    else {
      host.notify(
        t(
          statements.length > 1
            ? "run.explainOne"
            : target?.c.kind === "mongodb"
              ? "mongoshell.explainNo"
              : "run.explainNo",
        ),
        "error",
      );
    }
  };

  /**
   * Fetches page `page` of one result again: another page, another page size, or the same page
   * after edits were applied (`force`: they were just applied). The other results stay.
   */
  const loadPage = async (
    tabId: string,
    index: number,
    page: number,
    opts: { size?: number; force?: boolean } = {},
  ) => {
    const first = find(live.current, tabId);
    if (
      first?.kind !== "query" ||
      running.current.has(tabId) ||
      !first.run.sets[index]?.sql
    ) {
      return;
    }
    if (!opts.force && !(await discardOk(tabId, t("run.discardPage")))) return;
    const tab = find(live.current, tabId);
    const set = tab?.kind === "query" ? tab.run.sets[index] : undefined;
    const target = tab?.kind === "query" ? runnerFor(tab) : null;
    if (
      tab?.kind !== "query" ||
      !set ||
      !target ||
      running.current.has(tabId)
    ) {
      return;
    }
    const { c, runner } = target;
    if (!runner.run) return;
    const requestId = crypto.randomUUID();
    running.current.add(tabId);
    update((s) =>
      patchQuery(s, tabId, { run: { ...tab.run, running: true, requestId } }),
    );
    let fetched: QueryResult | undefined;
    try {
      const res = await runner.run(
        // A result remembers its database: a script may have moved on with `use`.
        {
          connId: c.id,
          db:
            set.result.mongo?.database ??
            set.db ??
            tab.db ??
            c.database ??
            null,
        },
        requestId,
        [set.sql],
        {
          continueOnError: false,
          pageSize: opts.size ?? set.result.paging?.pageSize ?? pageSize,
          page,
        },
      );
      const outcome = res.outcomes[0];
      fetched = outcome?.result ?? undefined;
      if (outcome?.error) host.notify(outcome.error.message, "error");
    } catch (e) {
      host.notify(toAppError(e).message, "error");
    }
    running.current.delete(tabId);
    update((s) => {
      const cur = find(s, tabId);
      if (cur?.kind !== "query") return s;
      const run = fetched ? withPage(cur.run, index, fetched) : cur.run;
      return patchQuery(s, tabId, {
        run: { ...run, running: false, requestId: undefined },
      });
    });
  };

  /** Shows another result (or the log) of a tab; edits pending on the shown one would be lost. */
  const showSet = async (tabId: string, index: number) => {
    const tab = find(live.current, tabId);
    if (tab?.kind !== "query" || tab.run.shown === index) return;
    if (!(await discardOk(tabId, t("run.discardSwitch")))) return;
    update((s) => {
      const cur = find(s, tabId);
      return cur?.kind === "query"
        ? patchQuery(s, tabId, { run: { ...cur.run, shown: index } })
        : s;
    });
  };

  /** The result's Count: all rows of its statement, kept with the result until the next run. */
  const countRows = async (tabId: string, index: number) => {
    const tab = find(live.current, tabId);
    const set = tab?.kind === "query" ? tab.run.sets[index] : undefined;
    const target = tab?.kind === "query" ? runnerFor(tab) : null;
    if (tab?.kind !== "query" || !set || !target?.runner.count) return;
    try {
      const total = await target.runner.count(
        {
          connId: target.c.id,
          db: set.db ?? tab.db ?? target.c.database ?? null,
        },
        set.sql,
      );
      update((s) => {
        const cur = find(s, tabId);
        return cur?.kind === "query" && cur.run.sets[index]?.sql === set.sql
          ? patchQuery(s, tabId, { run: withTotal(cur.run, index, total) })
          : s;
      });
    } catch (e) {
      host.notify(toAppError(e).message, "error");
    }
  };

  /**
   * An approved AI run finished: show it in the connection's query tab, without leaving another
   * connection's. A tab with unapplied edits or a run of its own keeps them: a new tab shows it.
   */
  const showRan = (
    connId: string,
    ran: {
      query: string;
      database: string | null;
      result?: QueryResult;
      error?: AppError;
    },
  ) => {
    const s = live.current;
    const cur = find(s, s.active);
    const here = connOf(cur) === connId;
    let tab = cur?.kind === "query" && here ? cur : recentQuery(s, connId);
    if (!tab || dirty.current.has(tab.id) || running.current.has(tab.id)) {
      if (!here) return;
      tab = openQuery(connId, ran.database ?? undefined);
    }
    const id = tab.id;
    const { query, database, ...outcome } = ran;
    const c = connById(connId);
    if (c?.kind === "redis") {
      // The CLI shows it in its transcript.
      update((s) => (here ? show(s, id) : s));
      requestCli(id, {
        kind: "show",
        text: query,
        db: redisDb(c, database),
        ...outcome,
      });
      return;
    }
    // Its Export and pages run where the AI ran it, not in the tab's database.
    const run = singleRun(query, outcome);
    run.sets = run.sets.map((set) => ({ ...set, db: database }));
    update((s) => patchQuery(here ? show(s, id) : s, id, { run }));
  };

  return {
    running,
    stop,
    runQuery,
    execute,
    executeAll,
    explain,
    loadPage,
    showSet,
    countRows,
    showRan,
  };
}
