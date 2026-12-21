import Editor, { type Monaco } from "@monaco-editor/react";
import type { editor } from "monaco-editor/editor";
import {
  memo,
  type ReactNode,
  type Ref,
  useCallback,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
} from "react";
import type { Editing } from "../../lib/editing";
import { bindEditorKeys } from "../../lib/editorKeys";
import type { PanelFont } from "../../lib/fonts";
import { persistable } from "../../lib/history";
import type { Host, PanelSpec } from "../../lib/host";
import { labelText, t, useT } from "../../lib/i18n";
import {
  type ActionId,
  actionOf,
  editorAction,
  keysOf,
  shortcutFree,
  tip,
  useKeymap,
} from "../../lib/keymap";
import { cliInput, forgetCli, setCliInput } from "../../lib/redisCli/store";
import { RUNNERS, type RunTarget } from "../../lib/run";
import { IDLE, LOG, type ResultSet, type Run } from "../../lib/run/model";
import { tellApart, where } from "../../lib/tabNames";
import {
  add,
  type CloseMode,
  closeSet,
  connOf,
  type DiffSide,
  type DiffTab,
  find,
  type KeyTab,
  moveDb,
  nextSeq,
  patchKey,
  patchQuery,
  pin,
  type QueryTab,
  recentQuery,
  remove,
  type SavedTab,
  type SavedTabs,
  type State,
  show,
  showKey,
  shownOf,
  type Tab,
  type TabInfo,
  tabConnIds,
  targetOf,
} from "../../lib/tabsStore";
import { useDark } from "../../lib/theme";
import type {
  AiSettings,
  CommandInfo,
  Connection,
  Kind,
  ObjectNode,
} from "../../lib/types";
import {
  connAddress,
  databaseOf,
  homeDb,
  redisDb,
  starterQuery,
} from "../../lib/util";
import {
  editorFamily,
  editorTheme,
  getQueryText,
  insertQueryText,
  LANGUAGE,
  setCompletionTarget,
  setQueryText,
} from "../../monaco";
import { AiPanel } from "../ai/AiPanel";
import { ContextMenu, type MenuEntry } from "../ContextMenu";
import { EditorHeader, HistoryToggle } from "../EditorHeader";
import { HISTORY_PANEL, HistorySide } from "../HistoryPanel";
import { EngineIcon, Icon, IconButton, KeyType } from "../Icon";
import { lazyComponent } from "../lazyComponent";
import { ErrorBox } from "../Modal";
import { ENGINE_MENUS, joinGroups } from "../menus";
import { PANELS } from "../panels";
import { sideLabel } from "../panels/mysql/schemaSide";
import { RedisCli } from "../panels/redis/RedisCli";
import { RedisKeyView } from "../panels/redis/RedisKeyView";
import { PanelRefresh } from "../panels/refresh";
import { RunButton } from "../RunButton";
import { DocumentView } from "../results/DocumentView";
import {
  EditBar,
  gridEdit,
  gridEditEntries,
  useResultEditing,
} from "../results/EditBar";
import { ResultGrid } from "../results/ResultGrid";
import { Pager, ResultStatus, ResultTabs, RunLog } from "../results/RunResults";
import { type SplitSize, Splitter, useStored } from "../Splitter";
import { trackStatement } from "../statementHighlight";
import { TabList } from "../TabList";
import { WindowControls } from "../WindowControls";
import { useQueryRuns } from "./useQueryRuns";

// Schema compare loads with its first tab, not with the app.
const SchemaDiff = lazyComponent(() =>
  import("../panels/mysql/SchemaDiff").then((m) => m.SchemaDiff),
);

export interface WorkspaceHandle {
  /** Shows a connection's most recent query tab, or opens one (in `newDb`). No-op while a tab of it is shown. */
  focusConnection: (connId: string, newDb?: string) => void;
  /** Picks `db` in the tree. The shown query tab of the connection stays shown and moves to `db`, unless it was opened from a table or collection (it keeps its database). From another connection's tab: its most recent plain query tab moves to `db` and is shown, else a new one opens in `db`. PostgreSQL: `schema` (a schema picked in the tree) is the tab's default schema in `db`. */
  setDb: (connId: string, db: string, schema?: string) => void;
  /** Before a connection is closed: asks when a tab of it has a transaction open on its kept session, which closing rolls back. False: the user chose to stay connected. */
  confirmDisconnect: (connId: string) => Promise<boolean>;
  /** The connection's session was closed: its tabs no longer hold an open transaction or connection. */
  sessionClosed: (connId: string) => void;
  /** Tabs of the connection with a transaction open: what saving it (which ends its sessions) would roll back. */
  openTransactions: (connId: string) => number;
  /** Stops what the tabs of a connection run. Resolves once the stops are sent, so the connection can be deleted after. */
  stopConnection: (connId: string) => Promise<void>;
  /** Always opens a new query tab. */
  newQuery: (connId: string, db?: string) => void;
  /** Opens (or shows) the query tab of a table/collection and runs its starter query. */
  openObject: (conn: Connection, node: ObjectNode) => void;
  /** Opens a Redis key's tab, or shows it if it is open. `preview` opens it in the connection's preview tab instead: the next preview replaces it, and a tab that is open already is only shown (pinned when `preview` is off). */
  openKey: (
    connId: string,
    db: string,
    key: string,
    type: string | null,
    opts?: { preview?: boolean },
  ) => void;
  /** Opens a schema comparison tab, or shows it if it is open. */
  openDiff: (left: DiffSide, right: DiffSide) => void;
  /** Adds text to the connection's shown, else most recent, else new query tab, keeping what it has. Never runs. */
  putQuery: (connId: string, text: string, db?: string) => void;
  /** Opens a new query tab holding `text`. Never runs. */
  newQueryWith: (connId: string, text: string, db?: string) => void;
  /** Opens a new query tab and runs `text` (read-only queries the app built). */
  runNew: (connId: string, text: string, db?: string, title?: string) => void;
  /** Opens a panel tab, or shows it if the same connection + panel + key is open. */
  openPanel: (spec: PanelSpec) => void;
  /** Shows the AI panel on the connection and sends `message`. */
  /** The open tabs as they are kept for the next start. */
  snapshot: () => SavedTabs;
  /** Queries still running, tabs with changes not yet applied, and transactions open on kept sessions: what a restart would end. */
  pending: () => { running: number; unapplied: number; transactions: number };
  /** Opens kept tabs whose connections still exist. */
  restore: (saved: SavedTabs) => void;
}

const EMPTY: State = { tabs: [], active: null, recent: [] };

/** A closed tab, with the text its editor held, for Ctrl+Shift+T. */
interface Closed {
  tab: Tab;
  text?: string;
}
const MAX_CLOSED = 20;

/**
 * How a tab shows in the strip: `icon` stays when it is pinned, `label` is dropped; `title` is the
 * tooltip. `conn` and `db` let tabs that share a name be told apart (`tellApart`).
 */
interface TabEntry {
  name: string;
  title: string;
  icon: ReactNode;
  label: ReactNode;
  conn?: string;
  db?: string;
}

let nextTab = 0;
const keyTabId = (connId: string, db: string, key: string) =>
  `key\0${connId}\0${db}\0${key}`;
const diffTabId = (left: DiffSide, right: DiffSide) =>
  `diff\0${left.connId}\0${left.db}\0${left.table ?? ""}\0${right.connId}\0${right.db}\0${right.table ?? ""}`;

/** A query tab's name in the strip: its title, else "Query" (numbered when there are several). */
const queryLabel = (tab: QueryTab) =>
  tab.title ??
  (tab.seq > 1 ? `${t("tabs.queryName")} ${tab.seq}` : t("tabs.queryName"));

/** The database a query tab runs in, as the tab strip and the editor header name it (SQLite: its file). */
const queryDbName = (tab: QueryTab, c: Connection) =>
  c.kind === "redis"
    ? `db${redisDb(c, tab.db)}`
    : c.kind === "sqlite"
      ? connAddress(c)
      : (tab.db ?? homeDb(c) ?? t("run.defaultDb"));

// The results pane also holds its toolbar, pager and edit bar; 380px leaves room for about ten rows.
const RESULTS: SplitSize = { initial: 380, min: 60, max: 2000 };
const AI_PANEL: SplitSize = { initial: 360, min: 260, max: 900 };
/** Rows per page of a result when the user has not picked another size. */
const DEFAULT_PAGE_SIZE = 100;

/** The text of a query tab: the editor's, or for Redis the CLI's input line. */
const textOf = (tabId: string, kind?: Kind) =>
  kind === "redis" ? cliInput(tabId) : getQueryText(tabId);

/** Replaces it as one edit; the Redis CLI also takes the keyboard. */
const setTextOf = (tabId: string, kind: Kind, text: string) =>
  kind === "redis"
    ? setCliInput(tabId, text, true)
    : setQueryText(tabId, kind, text);

const EDITOR_OPTIONS: editor.IStandaloneEditorConstructionOptions = {
  minimap: { enabled: false },
  scrollBeyondLastLine: false,
  // Follows splitter drags through a ResizeObserver.
  automaticLayout: true,
  lineNumbersMinChars: 3,
  padding: { top: 8 },
  tabSize: 2,
  fixedOverflowWidgets: true,
};

export function Workspace({
  ref,
  conn,
  db,
  connections,
  aiSettings,
  editorFont,
  resultsFont,
  onOpenSettings,
  onActivate,
  onKeysChanged,
  onKeysTouched,
  onReveal,
  host,
}: {
  ref: Ref<WorkspaceHandle>;
  /** The connection selected in the tree; what new tabs and the AI panel use while no tab shows one. */
  conn: Connection | null;
  /** Its current database. */
  db: string | null;
  connections: Connection[];
  editorFont: PanelFont;
  resultsFont: PanelFont;
  aiSettings: AiSettings | null;
  onOpenSettings: () => void;
  /** A tab of `connId` was shown, in `db`: the tree follows (unless `keepDb`: Redis, whose sidebar database only the sidebar changes). `object` is the table or collection a query tab came from; `tabId` tells another tab from a change to the same one. Must be stable. */
  onActivate: (
    connId: string,
    db: string | undefined,
    keepDb: boolean,
    object: string | null,
    tabId: string,
  ) => void;
  /** Keys were created, renamed or deleted on a connection, so the tree refetches them. */
  onKeysChanged: (connId: string) => void;
  /** A Redis command ran in `db`, or a key tab of it was shown: what it did to keys. */
  onKeysTouched: (
    connId: string,
    db: string,
    touched: Pick<CommandInfo, "key" | "creates" | "removes" | "refresh">,
  ) => void;
  /** Show a connection, database or table (`path` = [], [db] or [db, name]) in the sidebar. */
  onReveal: (connId: string, path: string[]) => void;
  /** Passed to engine menus and panels. */
  host: Host;
}) {
  const dark = useDark();
  const tr = useT();
  useKeymap();
  const [state, setState] = useState(EMPTY);
  // The newest state, readable right after an update (handlers run several updates per event).
  const live = useRef(state);
  const update = useCallback((change: (s: State) => State) => {
    live.current = change(live.current);
    setState(live.current);
  }, []);
  const editors = useRef(new Map<string, editor.IStandaloneCodeEditor>());
  // Query tabs whose result has unapplied edits.
  const dirty = useRef(new Set<string>());
  // A tab whose editor should take focus once it is shown (and mounted).
  const wantFocus = useRef<string | null>(null);
  // Closed tabs, newest first, for Ctrl+Shift+T.
  const closed = useRef<Closed[]>([]);
  // Panel tabs offer their reload here (panels/refresh.ts); the tab menu's Refresh runs them.
  const refreshers = useRef(new Map<string, Set<() => void>>());
  const registers = useRef(
    new Map<string, (reload: () => void) => () => void>(),
  );
  const [tabMenu, setTabMenu] = useState<{
    x: number;
    y: number;
    id: string;
  } | null>(null);
  const closeTabMenu = useCallback(() => setTabMenu(null), []);
  // Bumped to remount a comparison tab, which fetches again.
  const [reloads, setReloads] = useState<Record<string, number>>({});
  const [resultsHeight, setResultsHeight] = useStored(
    "layout.results",
    RESULTS.initial,
  );
  const [aiWidth, setAiWidth] = useStored("layout.aiPanel", AI_PANEL.initial);
  const [aiOpen, setAiOpen] = useStored<boolean>("layout.aiOpen", true);
  const [historyOpen, setHistoryOpen] = useStored<boolean>(
    "layout.historyOpen",
    false,
  );
  const [historyWidth, setHistoryWidth] = useStored(
    "layout.historyPanel",
    HISTORY_PANEL.initial,
  );
  const [pageSize, setPageSize] = useStored<number>(
    "run.pageSize",
    DEFAULT_PAGE_SIZE,
  );
  const [continueOnError, setContinueOnError] = useStored<boolean>(
    "run.continueOnError",
    false,
  );
  // The newest callbacks, for async code that outlives the render it started in.
  const latest = useRef({ onKeysTouched });
  useEffect(() => {
    latest.current = { onKeysTouched };
  });
  const editorOptions = useMemo(
    () => ({
      ...EDITOR_OPTIONS,
      fontSize: editorFont.size,
      fontFamily: editorFamily(editorFont.family),
    }),
    [editorFont],
  );

  const connById = (id: string) => connections.find((c) => c.id === id);
  const activeTab = find(state, state.active);
  const tabConnId = connOf(activeTab);
  const tabConn = tabConnId ? connById(tabConnId) : undefined;
  const tabDb =
    activeTab && activeTab.kind !== "diff" ? activeTab.db : undefined;
  // The AI panel follows the shown tab's connection; a comparison tab has none, so it keeps the last one.
  const aiConn = tabConn ?? conn;
  const aiDb = tabConn ? (tabDb ?? homeDb(tabConn)) : db;
  // A new tab opens where the user works: Redis in the sidebar's database (tabs keep their own), the others in the one in use.
  const newTabDb =
    aiConn?.kind === "redis"
      ? aiConn.id === conn?.id
        ? (db ?? undefined)
        : undefined
      : (aiDb ?? undefined);

  // What the shown tab came from, for the tree's highlight: a query tab's table or
  // collection, or a key tab's key, in the tree's `connId\0db\0name` form.
  const tabObject =
    activeTab?.kind === "query"
      ? activeTab.object
      : activeTab?.kind === "key"
        ? `${activeTab.connId}\0${activeTab.db}\0${activeTab.key}`
        : null;
  const tabId = activeTab?.id;
  useEffect(() => {
    if (tabConnId && tabId)
      onActivate(tabConnId, tabDb, tabConn?.kind === "redis", tabObject, tabId);
  }, [tabConnId, tabDb, tabConn?.kind, tabObject, tabId, onActivate]);

  // Showing a key tab tells the sidebar, which reveals the key if the user asked for that.
  const shownKey = activeTab?.kind === "key" ? activeTab : null;
  const shownKeyId = shownKey?.id;
  // biome-ignore lint/correctness/useExhaustiveDependencies: only switching to another key tab matters, not its other changes.
  useEffect(() => {
    if (shownKey) {
      latest.current.onKeysTouched(shownKey.connId, shownKey.db, {
        key: shownKey.key,
        creates: null,
        removes: [],
        refresh: false,
      });
    }
  }, [shownKeyId]);

  useEffect(() => {
    const id = wantFocus.current;
    if (id !== null && id === state.active && editors.current.has(id)) {
      editors.current.get(id)?.focus();
      wantFocus.current = null;
    }
  });

  const openQuery = (
    connId: string,
    queryDb?: string,
    title: string | null = null,
    object: string | null = null,
  ): QueryTab => {
    const tab: QueryTab = {
      kind: "query",
      id: `q${++nextTab}`,
      connId,
      db: queryDb,
      title,
      object,
      // Unnamed tabs are numbered across connections, so their names never repeat.
      seq: nextSeq(live.current),
      run: IDLE,
    };
    // A table's tab shows a result, so only blank tabs ask for the cursor.
    wantFocus.current = title === null && object === null ? tab.id : null;
    update((s) => add(s, tab));
    return tab;
  };

  /**
   * The tab to put a query in: the shown one, else the connection's most recent, else a new one.
   * A tab with a kept PostgreSQL session does not follow the query to another database behind
   * the user's back: the session ends first (asking, with a transaction open), and when the
   * user keeps it, a new tab takes the query.
   */
  const queryTabFor = async (
    connId: string,
    queryDb?: string,
  ): Promise<QueryTab> => {
    const s = live.current;
    const cur = find(s, s.active);
    const tab =
      cur?.kind === "query" && cur.connId === connId
        ? cur
        : recentQuery(s, connId);
    if (!tab) return openQuery(connId, queryDb);
    if (queryDb !== undefined && !(await endMovedSession(tab.id, queryDb))) {
      return openQuery(connId, queryDb);
    }
    update((s) =>
      show(
        queryDb === undefined ? s : patchQuery(s, tab.id, { db: queryDb }),
        tab.id,
      ),
    );
    return tab;
  };

  /** Adds `text` to a query tab, keeping what it has, and shows it. Nothing runs: the user reviews it first. A Redis tab's command line takes it in place of what is typed. */
  const putQuery = async (connId: string, text: string, queryDb?: string) => {
    const c = connById(connId);
    if (!c) return;
    const tab = await queryTabFor(connId, queryDb);
    if (c.kind === "redis") setCliInput(tab.id, text, true);
    else insertQueryText(tab.id, c.kind, text);
    wantFocus.current = tab.id;
  };

  const {
    running,
    stop,
    endSession,
    setKeep,
    finishSession,
    runQuery,
    execute,
    executeAll,
    explain,
    loadPage,
    showSet,
    countRows,
    showRan,
  } = useQueryRuns({
    live,
    update,
    editors,
    dirty,
    connById,
    openQuery,
    continueOnError,
    pageSize,
    host,
  });

  /** Tabs of a connection with a transaction open on their kept session. */
  const txnCount = (connId: string) =>
    live.current.tabs.filter(
      (t) => t.kind === "query" && t.connId === connId && t.txn,
    ).length;

  /**
   * A kept PostgreSQL session cannot follow its tab to another database: it ends first, asking
   * when a transaction is open. False: the user kept it, so the tab stays where it is. A SQLite
   * file is one database, so its session stays.
   */
  const endMovedSession = async (tabId: string, db: string) => {
    const tab = find(live.current, tabId);
    const c = tab?.kind === "query" ? connById(tab.connId) : undefined;
    if (
      tab?.kind !== "query" ||
      !tab.keep ||
      !c ||
      c.kind === "sqlite" ||
      (tab.db ?? homeDb(c)) === db
    ) {
      return true;
    }
    return endSession(tabId);
  };

  /** Closes tabs after one question about any with unapplied changes or an open transaction; each is remembered for Ctrl+Shift+T. */
  const closeTabs = async (ids: string[]) => {
    const unapplied = ids.filter((id) => dirty.current.has(id)).length;
    if (
      unapplied > 0 &&
      !(await host.confirm({
        title: tr("tabs.discardTitle"),
        message:
          unapplied === 1
            ? tr("tabs.discardOne")
            : tr("tabs.discardMany", { n: unapplied }),
        confirmLabel: tr("tabs.discardClose"),
      }))
    ) {
      return;
    }
    // Closing a tab ends the session it keeps, which rolls its transaction back.
    const open = ids.filter((id) => {
      const tab = find(live.current, id);
      return tab?.kind === "query" && tab.txn;
    }).length;
    if (
      open > 0 &&
      !(await host.confirm({
        title: tr("pgsession.endTitle"),
        message:
          open === 1
            ? tr("pgsession.endMessage")
            : tr("pgsession.endMessageMany", { n: open }),
        confirmLabel: tr("pgsession.endConfirm"),
      }))
    ) {
      return;
    }
    // Tabs may have opened or closed while the question was open.
    const tabs = ids.flatMap((id) => find(live.current, id) ?? []);
    for (const tab of tabs) {
      // The result is not worth keeping; the editor text is.
      const kept: Closed =
        tab.kind === "query"
          ? {
              tab: { ...tab, run: IDLE, txn: undefined },
              text: textOf(tab.id, connById(tab.connId)?.kind),
            }
          : { tab };
      closed.current = [kept, ...closed.current].slice(0, MAX_CLOSED);
      forgetTab(tab.id);
    }
    update((s) =>
      remove(
        s,
        tabs.map((t) => t.id),
      ),
    );
  };
  const closeTab = (id: string) => closeTabs([id]);

  /** Drops what the workspace keeps for a tab that goes away. A query left running in it would only hold its connection. */
  const forgetTab = (id: string) => {
    stop(id);
    endSession(id, false);
    forgetCli(id);
    dirty.current.delete(id);
    running.current.delete(id);
    refreshers.current.delete(id);
    registers.current.delete(id);
  };

  // Tabs of a deleted connection go with it.
  // biome-ignore lint/correctness/useExhaustiveDependencies: only a changed connection list matters.
  useEffect(() => {
    const ids = new Set(connections.map((c) => c.id));
    const gone = live.current.tabs.filter(
      (t) => !tabConnIds(t).every((id) => ids.has(id)),
    );
    for (const t of gone) forgetTab(t.id);
    if (gone.length > 0) {
      update((s) =>
        remove(
          s,
          gone.map((t) => t.id),
        ),
      );
    }
  }, [connections]);

  /** The register function a panel tab's panel gets; one per tab so its identity is stable. */
  const registerFor = (id: string) => {
    let register = registers.current.get(id);
    if (!register) {
      register = (reload) => {
        const set = refreshers.current.get(id) ?? new Set<() => void>();
        refreshers.current.set(id, set);
        set.add(reload);
        return () => {
          set.delete(reload);
        };
      };
      registers.current.set(id, register);
    }
    return register;
  };

  /** The header's database chip picked a database for a query tab: what `USE` does (a table's tab moved elsewhere becomes a plain one). */
  const onDb = useCallback(
    async (tabId: string, name: string) => {
      if (await commands.current.endMovedSession(tabId, name)) {
        update((s) => moveDb(s, tabId, name));
      }
    },
    [update],
  );
  /** The schema chip picked a schema (null: the server's) for a PostgreSQL query tab, which it pins to the database it shows. */
  const onSchema = useCallback(
    (tabId: string, db: string, schema: string | null) =>
      update((s) => patchQuery(s, tabId, { db, schema: schema ?? undefined })),
    [update],
  );
  const onKeep = useCallback(
    (tabId: string, keep: boolean) => commands.current.setKeep(tabId, keep),
    [],
  );
  const onFinish = useCallback(
    (tabId: string, commit: boolean) =>
      commands.current.finishSession(tabId, commit),
    [],
  );

  /** A command ran in a Redis tab's CLI: the tab follows its `SELECT`, and the sidebar learns what it did to keys. */
  const onCliRan = useCallback(
    (tabId: string, at: string, info: CommandInfo) => {
      const tab = find(live.current, tabId);
      if (tab?.kind !== "query") return;
      const { select } = info;
      if (select !== null) update((s) => moveDb(s, tabId, select));
      latest.current.onKeysTouched(tab.connId, at, info);
    },
    [update],
  );

  /** Lays out the selection, or the whole editor, as one undoable edit; SQL it cannot parse stays. */
  const format = async (tabId: string, kind: Kind) => {
    // Imported on first use: the formatters are large and stay out of the startup bundle.
    const { formatMongo, formatSql } = await import("../../lib/format");
    const ed = editors.current.get(tabId);
    const model = ed?.getModel();
    if (!ed || !model) return;
    const selection = ed.getSelection();
    const range =
      selection && !selection.isEmpty() ? selection : model.getFullModelRange();
    const source = model.getValueInRange(range);
    const out =
      kind === "mongodb"
        ? { text: formatMongo(source) }
        : formatSql(
            source,
            kind === "sqlite" || kind === "postgres" ? kind : "mysql",
          );
    if ("text" in out) {
      ed.pushUndoStop();
      ed.executeEdits("format", [{ range, text: out.text }]);
      ed.pushUndoStop();
    } else {
      host.notify(
        "error" in out
          ? t("run.formatFailed", { error: out.error })
          : t("run.formatDelimiter"),
        "error",
      );
    }
  };

  // Monaco keeps the actions registered at mount; route them to the latest closures.
  const toggleHistory = useCallback(
    () => setHistoryOpen((open) => !open),
    [setHistoryOpen],
  );
  const commands = useRef({
    execute,
    executeAll,
    explain,
    format,
    stop,
    endMovedSession,
    setKeep,
    finishSession,
    loadPage,
    showSet,
    countRows,
    toggleHistory,
  });
  useEffect(() => {
    commands.current = {
      execute,
      executeAll,
      explain,
      format,
      stop,
      endMovedSession,
      setKeep,
      finishSession,
      loadPage,
      showSet,
      countRows,
      toggleHistory,
    };
  });

  // Stable, so the memoized panes keep their props.
  const onDirty = useCallback((tabId: string, isDirty: boolean) => {
    if (isDirty) dirty.current.add(tabId);
    else dirty.current.delete(tabId);
  }, []);
  const onRerun = useCallback((tabId: string) => {
    const tab = find(live.current, tabId);
    if (tab?.kind !== "query") return;
    const { shown, sets } = tab.run;
    commands.current.loadPage(
      tabId,
      shown,
      sets[shown]?.result.paging?.page ?? 0,
      {
        force: true,
      },
    );
  }, []);
  const onShow = useCallback(
    (tabId: string, index: number) => commands.current.showSet(tabId, index),
    [],
  );
  const onPage = useCallback(
    (tabId: string, page: number) =>
      commands.current.loadPage(tabId, shownOf(live.current, tabId), page),
    [],
  );
  const onSize = useCallback(
    (tabId: string, size: number) => {
      setPageSize(size);
      commands.current.loadPage(tabId, shownOf(live.current, tabId), 0, {
        size,
      });
    },
    [setPageSize],
  );
  const onCount = useCallback(
    (tabId: string) =>
      commands.current.countRows(tabId, shownOf(live.current, tabId)),
    [],
  );

  const closeHistory = useCallback(
    () => setHistoryOpen(false),
    [setHistoryOpen],
  );
  const onToggleContinue = useCallback(
    () => setContinueOnError((on) => !on),
    [setContinueOnError],
  );
  const onRun = useCallback(
    (tabId: string) => commands.current.execute(tabId),
    [],
  );
  const onRunAll = useCallback(
    (tabId: string) => commands.current.executeAll(tabId),
    [],
  );
  const onExplain = useCallback(
    (tabId: string) => commands.current.explain(tabId),
    [],
  );
  const onStop = useCallback(
    (tabId: string) => commands.current.stop(tabId),
    [],
  );
  /** History's double-click: the text goes in at the caret (over a selection), and nothing runs. */
  const insertAtCaret = useCallback((tabId: string, text: string) => {
    const ed = editors.current.get(tabId);
    const selection = ed?.getSelection();
    if (!ed || !selection) return;
    ed.pushUndoStop();
    ed.executeEdits("history", [
      { range: selection, text, forceMoveMarkers: true },
    ]);
    ed.pushUndoStop();
    ed.focus();
  }, []);

  const onMount = useCallback(
    (
      tabId: string,
      ed: editor.IStandaloneCodeEditor,
      monaco: Monaco,
      kind: Kind,
    ) => {
      editors.current.set(tabId, ed);
      ed.onDidDispose(() => editors.current.delete(tabId));
      // Monaco keeps these for the editor's life, so they reach the newest closures through refs;
      // when the user changes a shortcut the editor rebinds itself.
      bindEditorKeys(ed, monaco, kind, (id) => {
        switch (id) {
          case "mysql.run":
          case "postgres.run":
          case "sqlite.run":
          case "mongodb.run":
            return commands.current.execute(tabId);
          case "mysql.runAll":
          case "postgres.runAll":
          case "sqlite.runAll":
          case "mongodb.runAll":
            return commands.current.executeAll(tabId);
          case "mysql.explain":
          case "postgres.explain":
          case "sqlite.explain":
          case "mongodb.explain":
            return commands.current.explain(tabId);
          case "mysql.format":
          case "postgres.format":
          case "sqlite.format":
          case "mongodb.format":
            return commands.current.format(tabId, kind);
          case "mysql.stop":
          case "postgres.stop":
          case "sqlite.stop":
          case "mongodb.stop":
            return commands.current.stop(tabId);
          default:
            return shortcut.current.actions[id]?.();
        }
      });
      const runner = RUNNERS[kind];
      if (runner.scripts) {
        const marks = trackStatement(ed, runner);
        ed.onDidDispose(() => marks.dispose());
      }
      if (wantFocus.current === tabId) {
        ed.focus();
        wantFocus.current = null;
      }
    },
    [],
  );

  useImperativeHandle(ref, () => ({
    focusConnection: (connId, newDb) => {
      const s = live.current;
      const cur = find(s, s.active);
      if (connOf(cur) === connId) return;
      const tab = recentQuery(s, connId);
      if (tab) update((s) => show(s, tab.id));
      else openQuery(connId, newDb);
    },
    setDb: async (connId, name, schema) => {
      const s = live.current;
      const cur = find(s, s.active);
      // A PostgreSQL schema picks its database too, and the tab's schema.
      const to = schema === undefined ? { db: name } : { db: name, schema };
      if (cur?.kind === "query" && cur.connId === connId) {
        if (cur.object === null && (await endMovedSession(cur.id, name)))
          update((s) => patchQuery(s, cur.id, to));
        return;
      }
      const plain = s.recent
        .map((id) => find(s, id))
        .find(
          (t): t is QueryTab =>
            t?.kind === "query" && t.connId === connId && t.object === null,
        );
      if (!plain) {
        const tab = openQuery(connId, name);
        if (schema !== undefined) update((s) => patchQuery(s, tab.id, to));
      } else if (await endMovedSession(plain.id, name)) {
        update((s) => show(patchQuery(s, plain.id, to), plain.id));
      }
    },
    openTransactions: txnCount,
    confirmDisconnect: async (connId) => {
      const open = txnCount(connId);
      return (
        open === 0 ||
        host.confirm({
          title: tr("pgsession.endTitle"),
          message:
            open === 1
              ? tr("pgsession.endMessage")
              : tr("pgsession.endMessageMany", { n: open }),
          confirmLabel: tr("pgsession.endConfirm"),
        })
      );
    },
    sessionClosed: (connId) =>
      update((s) => ({
        ...s,
        tabs: s.tabs.map((t) =>
          t.kind === "query" && t.connId === connId && t.keep
            ? { ...t, txn: undefined, opened: undefined }
            : t,
        ),
      })),
    stopConnection: async (connId) => {
      await Promise.all(
        live.current.tabs
          .filter((t) => t.kind === "query" && t.connId === connId)
          .map((t) => stop(t.id)),
      );
    },
    newQuery: (connId, newDb) => {
      openQuery(connId, newDb);
    },
    openObject: (c, node) => {
      const object = `${c.id}\0${node.path.join("\0")}`;
      const objectDb = databaseOf(node);
      const query = starterQuery(c.kind, node);
      let tab = live.current.tabs.find(
        (t) => t.kind === "query" && t.object === object,
      );
      if (tab) {
        const id = tab.id;
        const text = textOf(id, c.kind).trim();
        // Text the user wrote in the tab stays: show the tab, change and run nothing.
        if (text !== "" && text !== query.trim()) {
          update((s) => show(s, id));
          return;
        }
        update((s) => show(patchQuery(s, id, { db: objectDb }), id));
      } else {
        tab = openQuery(c.id, objectDb, null, object);
      }
      setTextOf(tab.id, c.kind, query);
      // Starter queries only read (and are capped), so opening a leaf runs it right away.
      runQuery(tab.id, query);
    },
    openKey: (connId, keyDb, key, type, opts) => {
      const id = keyTabId(connId, keyDb, key);
      const preview = opts?.preview === true;
      update((s) =>
        showKey(s, {
          kind: "key",
          id,
          connId,
          db: keyDb,
          key,
          type,
          preview,
        }),
      );
    },
    openDiff: (left, right) => {
      const id = diffTabId(left, right);
      update((s) =>
        find(s, id) ? show(s, id) : add(s, { kind: "diff", id, left, right }),
      );
    },
    putQuery,
    newQueryWith: (connId, text, queryDb) => {
      const c = connById(connId);
      if (!c) return;
      const tab = openQuery(connId, queryDb);
      setTextOf(tab.id, c.kind, text);
    },
    runNew: (connId, text, queryDb, title) => {
      const c = connById(connId);
      if (!c) return;
      const tab = openQuery(connId, queryDb, title ?? null);
      setTextOf(tab.id, c.kind, text);
      runQuery(tab.id, text);
    },
    openPanel: (spec) => {
      const id = `panel\0${spec.connId}\0${spec.panel}\0${spec.key ?? ""}`;
      update((s) =>
        find(s, id)
          ? show(s, id)
          : add(s, {
              kind: "panel",
              id,
              connId: spec.connId,
              db: spec.db,
              title: spec.title,
              panel: spec.panel,
              props: spec.props ?? {},
            }),
      );
    },
    pending: () => ({
      running: running.current.size,
      unapplied: dirty.current.size,
      transactions: live.current.tabs.filter((t) => t.kind === "query" && t.txn)
        .length,
    }),
    snapshot: () => {
      const s = live.current;
      const tabs = s.tabs.map((t): SavedTab => {
        const pinned = t.pinned === true;
        if (t.kind === "query") {
          const kind = connById(t.connId)?.kind;
          return {
            kind: "query",
            pinned,
            connId: t.connId,
            db: t.db,
            title: t.title,
            object: t.object,
            seq: t.seq,
            text: persistable(textOf(t.id, kind), kind),
            schema: t.schema,
            keep: t.keep,
          };
        }
        if (t.kind === "key") {
          return {
            kind: "key",
            pinned,
            connId: t.connId,
            db: t.db,
            key: t.key,
            type: t.type,
            preview: t.preview,
          };
        }
        if (t.kind === "panel") {
          return {
            kind: "panel",
            pinned,
            id: t.id,
            connId: t.connId,
            db: t.db,
            title: t.title,
            panel: t.panel,
            props: t.props,
          };
        }
        return { kind: "diff", pinned, left: t.left, right: t.right };
      });
      const active = s.tabs.findIndex((t) => t.id === s.active);
      return { tabs, active: active < 0 ? null : active };
    },
    restore: (saved) => {
      const tabs: Tab[] = [];
      let shown: string | null = null;
      saved.tabs.forEach((s, i) => {
        const tab = revive(s);
        if (!tab) return;
        tabs.push(tab);
        if (i === saved.active) shown = tab.id;
      });
      const last = tabs[tabs.length - 1];
      if (!last) return;
      update((s) =>
        show({ ...s, tabs: [...s.tabs, ...tabs] }, shown ?? last.id),
      );
    },
  }));

  const renameKey = (tab: KeyTab, to: string) =>
    update((s) => {
      const renamed = {
        ...tab,
        key: to,
        id: keyTabId(tab.connId, tab.db, to),
        preview: false,
      };
      return {
        tabs: s.tabs.map((t) => (t.id === tab.id ? renamed : t)),
        active: s.active === tab.id ? renamed.id : s.active,
        recent: s.recent.map((r) => (r === tab.id ? renamed.id : r)),
      };
    });

  /** A kept tab as a live one; null when its connection is gone. Query text goes into a new editor model. */
  const revive = (s: SavedTab): Tab | null => {
    const pinned = s.pinned;
    if (s.kind === "diff") {
      if (!connById(s.left.connId) || !connById(s.right.connId)) return null;
      return {
        kind: "diff",
        id: diffTabId(s.left, s.right),
        left: s.left,
        right: s.right,
        pinned,
      };
    }
    const c = connById(s.connId);
    if (!c) return null;
    if (s.kind === "key") {
      return {
        kind: "key",
        id: keyTabId(s.connId, s.db, s.key),
        connId: s.connId,
        db: s.db,
        key: s.key,
        type: s.type,
        preview: s.preview,
        pinned,
      };
    }
    if (s.kind === "panel") {
      return {
        kind: "panel",
        id: s.id,
        connId: s.connId,
        db: s.db,
        title: s.title,
        panel: s.panel,
        props: s.props,
        pinned,
      };
    }
    const id = `q${++nextTab}`;
    setTextOf(id, c.kind, s.text);
    return {
      kind: "query",
      id,
      connId: s.connId,
      db: s.db,
      schema: s.schema,
      keep: s.keep,
      title: s.title,
      object: s.object,
      seq: s.seq,
      run: IDLE,
      pinned,
    };
  };

  /** Shows the tab (so the tree follows it), then its connection, database, table or key in the sidebar. */
  const reveal = (tab: Tab) => {
    if (tab.kind === "diff") return;
    update((s) => show(s, tab.id));
    if (tab.kind === "key") {
      host.revealKey(tab.connId, tab.db, tab.key);
      return;
    }
    const c = connById(tab.connId);
    const name =
      c?.kind === "redis"
        ? redisDb(c, tab.db)
        : (tab.db ?? (c && homeDb(c)) ?? undefined);
    // A table's tab remembers the node it came from: "connId\0db\0name".
    onReveal(
      tab.connId,
      tab.kind === "query" && tab.object !== null
        ? tab.object.split("\0").slice(1)
        : name === undefined
          ? []
          : [name],
    );
  };

  const renameTab = async (tab: QueryTab) => {
    const values = await host.prompt({
      title: tr("tabs.renameTitle"),
      message: tr("tabs.renameHint"),
      fields: [
        {
          name: "title",
          label: tr("tabs.renameLabel"),
          value: queryLabel(tab),
        },
      ],
    });
    if (!values) return;
    const title = values.title.trim();
    // OK on the shown "Query 2" keeps the tab unnamed, so it stays counted and follows the
    // language; a cleared name takes the next free number rather than its old one.
    if (title === queryLabel(tab)) return;
    update((s) =>
      patchQuery(
        s,
        tab.id,
        title ? { title } : { title: null, seq: nextSeq(s) },
      ),
    );
  };

  const duplicateTab = (
    tab: Extract<Tab, { kind: "query" }>,
    c: Connection,
  ) => {
    // The copy keeps its own session (opened by its first run) in the same schema.
    const { schema, keep } = tab;
    const copy = { ...openQuery(tab.connId, tab.db, tab.title), schema, keep };
    update((s) => patchQuery(s, copy.id, { schema, keep }));
    setTextOf(copy.id, c.kind, textOf(tab.id, c.kind));
    // Next to the original, unless that sits among the pinned tabs.
    if (!tab.pinned) {
      update((s) => {
        const at = s.tabs.findIndex((t) => t.id === tab.id);
        const tabs = s.tabs.filter((t) => t.id !== copy.id);
        tabs.splice(at + 1, 0, copy);
        return { ...s, tabs };
      });
    }
  };

  /** Left and right trade places; the tab gets the id of that pair, or the open tab of it is shown. */
  const swapSides = (tab: DiffTab) => {
    const id = diffTabId(tab.right, tab.left);
    update((s) => {
      if (find(s, id)) return show(s, id);
      const swapped: Tab = { ...tab, id, left: tab.right, right: tab.left };
      return {
        tabs: s.tabs.map((t) => (t.id === tab.id ? swapped : t)),
        active: s.active === tab.id ? id : s.active,
        recent: s.recent.map((r) => (r === tab.id ? id : r)),
      };
    });
  };

  /** Ctrl+Shift+T: the last closed tab again, skipping those whose connection is gone. */
  const reopenClosed = () => {
    for (
      let last = closed.current.shift();
      last;
      last = closed.current.shift()
    ) {
      const { tab, text } = last;
      if (!tabConnIds(tab).every((id) => connById(id))) continue;
      if (find(live.current, tab.id)) {
        update((s) => show(s, tab.id));
        return;
      }
      // A query tab gets a new editor, since the old one went with the tab.
      const next: Tab =
        tab.kind === "query"
          ? {
              ...tab,
              id: `q${++nextTab}`,
              pinned: undefined,
              // Its old number may have gone to a newer tab meanwhile.
              ...(tab.title === null ? { seq: nextSeq(live.current) } : {}),
            }
          : { ...tab, pinned: undefined };
      if (next.kind === "query") {
        const c = connById(next.connId);
        if (c) setTextOf(next.id, c.kind, text ?? "");
      }
      update((s) => (next.kind === "key" ? showKey(s, next) : add(s, next)));
      if (tab.pinned) update((s) => pin(s, next.id, true));
      return;
    }
  };

  // Shortcuts that act on the shown tab, called by the window below
  // and by a focused editor, which sees its keys first. Stop only exists while something runs.
  const activeRunning = activeTab?.kind === "query" && activeTab.run.running;
  const stopRunning =
    activeRunning && activeTab ? () => stop(activeTab.id) : undefined;
  const shortcut = useRef<{
    engine?: Kind;
    actions: Partial<Record<ActionId, () => void>>;
  }>({ actions: {} });
  useEffect(() => {
    shortcut.current = {
      engine: tabConn?.kind,
      actions: {
        "common.closeTab": () => {
          const id = live.current.active;
          if (id !== null) closeTab(id);
        },
        "common.reopenTab": reopenClosed,
        "common.history": () => {
          if (find(live.current, live.current.active)?.kind === "query") {
            toggleHistory();
          }
        },
        "mysql.stop": stopRunning,
        "postgres.stop": stopRunning,
        "sqlite.stop": stopRunning,
        "mongodb.stop": stopRunning,
      },
    };
  });
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!shortcutFree(e)) return;
      // The tab's engine decides: its own action on these keys comes first, and is not ours.
      const id = actionOf(e, shortcut.current.engine);
      const run = id && shortcut.current.actions[id];
      if (!run) return;
      e.preventDefault();
      run();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const tabMenuItems = (tab: Tab): MenuEntry[] => {
    const id = tab.id;
    const infos: TabInfo[] = state.tabs.map((t) => ({
      id: t.id,
      pinned: t.pinned,
      connIds: tabConnIds(t),
    }));
    const connId = connOf(tab);
    const c = connId === undefined ? undefined : connById(connId);
    const closing = (
      label: string,
      mode: CloseMode,
      forConn?: string,
    ): MenuEntry => {
      const ids = closeSet(infos, id, mode, forConn);
      return {
        label,
        disabled: ids.length === 0,
        onSelect: () => closeTabs(ids),
      };
    };
    const own: MenuEntry[] = [];
    if (tab.kind === "query" && c) {
      const text = textOf(id, c.kind);
      own.push(
        { label: tr("tabs.rename"), onSelect: () => renameTab(tab) },
        { label: tr("tabs.duplicate"), onSelect: () => duplicateTab(tab, c) },
        {
          label: tr("tabs.copyQuery"),
          disabled: text === "",
          onSelect: () => host.copy(text, tr("tabs.queryWhat")),
        },
      );
    } else if (tab.kind === "panel" && refreshers.current.get(id)?.size) {
      own.push({
        label: tr("common.refresh"),
        onSelect: () => {
          for (const reload of refreshers.current.get(id) ?? []) reload();
        },
      });
    } else if (tab.kind === "key" && tab.preview) {
      own.push({
        label: tr("tabs.keepOpen"),
        onSelect: () => update((s) => patchKey(s, id, { preview: false })),
      });
    } else if (tab.kind === "diff") {
      own.push(
        {
          label: tr("tabs.reload"),
          onSelect: () => setReloads((r) => ({ ...r, [id]: (r[id] ?? 0) + 1 })),
        },
        { label: tr("tabs.swapSides"), onSelect: () => swapSides(tab) },
      );
    }
    return joinGroups(
      [
        {
          label: tip(tr("tabs.close"), "common.closeTab"),
          onSelect: () => closeTab(id),
        },
        closing(tr("tabs.closeOthers"), "others"),
        closing(tr("tabs.closeRight"), "right"),
        ...(c
          ? [
              closing(
                tr("tabs.closeConn", { name: c.name }),
                "connection",
                c.id,
              ),
            ]
          : []),
        closing(tr("tabs.closeAll"), "all"),
      ],
      [
        {
          label: tab.pinned ? tr("tabs.unpin") : tr("tabs.pin"),
          onSelect: () => update((s) => pin(s, id, !tab.pinned)),
        },
        ...(tab.kind === "diff"
          ? []
          : [{ label: tr("tabs.reveal"), onSelect: () => reveal(tab) }]),
      ],
      own,
    );
  };

  /** What a tab's strip entry shows; null while its connection is gone. `title` is the tooltip: full name, connection, database. */
  const tabEntry = (t: Tab): TabEntry | null => {
    if (t.kind === "diff") {
      const l = connById(t.left.connId);
      const r = connById(t.right.connId);
      if (!l || !r) return null;
      const name = `${sideLabel({ conn: l, db: t.left.db, table: t.left.table })} ↔ ${sideLabel({ conn: r, db: t.right.db, table: t.right.table })}`;
      return {
        name,
        title: name,
        icon: <Icon name="compare" />,
        label: <span className="tab-label">{name}</span>,
      };
    }
    const c = connById(t.connId);
    if (!c) return null;
    if (t.kind === "key") {
      const db = `db${t.db}`;
      return {
        name: t.key,
        title: `${t.key}\n${c.name} · ${db}${t.preview ? ` (${tr("tabs.preview")})` : ""}`,
        icon: <KeyType type={t.type} />,
        label: (
          <span
            className={t.preview ? "tab-label key preview" : "tab-label key"}
          >
            {t.key}
          </span>
        ),
        conn: c.name,
        db,
      };
    }
    if (t.kind === "panel") {
      const title = labelText(t.title);
      return {
        name: title,
        title: `${title}\n${where({ conn: c.name, db: t.db })}`,
        icon: <EngineIcon kind={c.kind} />,
        label: <span className="tab-label">{title}</span>,
        conn: c.name,
        db: t.db,
      };
    }
    const label = queryLabel(t);
    const db = queryDbName(t, c);
    return {
      name: label,
      title: `${label}\n${c.name} · ${c.file ?? db}`,
      icon: <EngineIcon kind={c.kind} />,
      label: <span className="tab-label">{label}</span>,
      conn: c.name,
      db,
    };
  };
  const entries = state.tabs.flatMap((t) => {
    const entry = tabEntry(t);
    return entry ? [{ tab: t, ...entry }] : [];
  });
  // Two connections of one engine (a copied connection) share an icon, so once query tabs span
  // several connections each says which one it is.
  const connPrefix =
    new Set(state.tabs.flatMap((t) => (t.kind === "query" ? [t.connId] : [])))
      .size > 1;
  const apart = tellApart(
    entries.map((e) => ({
      id: e.tab.id,
      // The prefix already tells connections apart, so only the database is left to tell.
      name:
        connPrefix && e.tab.kind === "query" ? `${e.conn}\0${e.name}` : e.name,
      conn: e.conn,
      db: e.db,
    })),
  );

  const menuTab = tabMenu ? find(state, tabMenu.id) : undefined;

  return (
    <section className="workspace">
      <div className="workspace-main">
        <header className="toolbar" data-tauri-drag-region="deep">
          <div
            className="tabs"
            role="tablist"
            aria-label={tr("tabs.bar")}
            // A mouse wheel only turns vertically; let it scroll the strip sideways.
            onWheel={(e) => {
              e.currentTarget.scrollLeft += e.deltaY;
            }}
          >
            {entries.map(({ tab: t, ...entry }) => {
              const meta = apart.get(t.id);
              return (
                <StripTab
                  key={t.id}
                  selected={t.id === state.active}
                  pinned={t.pinned === true}
                  name={entry.name}
                  prod={(t.kind === "diff"
                    ? [t.left.connId, t.right.connId]
                    : [t.connId]
                  ).some((id) => connById(id)?.production)}
                  title={entry.title}
                  icon={entry.icon}
                  onSelect={() => update((s) => show(s, t.id))}
                  onKeep={
                    t.kind === "key" && t.preview
                      ? () =>
                          update((s) => patchKey(s, t.id, { preview: false }))
                      : undefined
                  }
                  onClose={() => closeTab(t.id)}
                  onMenu={(x, y) => setTabMenu({ x, y, id: t.id })}
                >
                  {connPrefix && t.kind === "query" && (
                    <span className="tab-conn">{entry.conn} ·</span>
                  )}
                  {entry.label}
                  {meta && <span className="tab-meta">{meta}</span>}
                </StripTab>
              );
            })}
          </div>
          <IconButton
            icon="plus"
            label={tr("tabs.new")}
            disabled={!aiConn}
            onClick={() => aiConn && openQuery(aiConn.id, newTabDb)}
          />
          <TabList
            // The list has room, so it always says where each tab runs.
            items={entries.map(({ tab: t, ...entry }) => ({
              id: t.id,
              title: entry.title,
              body: (
                <>
                  {entry.icon}
                  {entry.label}
                  {entry.conn && (
                    <span className="tab-meta">{where(entry)}</span>
                  )}
                </>
              ),
            }))}
            activeId={state.active}
            onSelect={(id) => update((s) => show(s, id))}
          />
          <span className="spacer" />
          <button
            type="button"
            className="btn toggle"
            aria-pressed={aiOpen}
            title={aiOpen ? tr("ai.hidePanel") : tr("ai.showPanel")}
            onClick={() => setAiOpen(!aiOpen)}
          >
            <Icon name="sparkle" />
            AI
          </button>
          {!aiOpen && <WindowControls />}
        </header>
        {/* Every tab stays mounted, hidden, so editors, results and key views survive switching. */}
        {state.tabs.map((t) => {
          const hidden = t.id !== state.active;
          if (t.kind === "diff") {
            const l = connById(t.left.connId);
            const r = connById(t.right.connId);
            return (
              l &&
              r && (
                <SchemaDiff
                  key={`${t.id}\0${reloads[t.id] ?? 0}`}
                  left={{ conn: l, db: t.left.db, table: t.left.table }}
                  right={{ conn: r, db: t.right.db, table: t.right.table }}
                  hidden={hidden}
                  dark={dark}
                  options={editorOptions}
                  host={host}
                />
              )
            );
          }
          const c = connById(t.connId);
          if (!c) return null;
          if (t.kind === "key") {
            return (
              <RedisKeyView
                key={t.id}
                conn={c}
                db={t.db}
                keyName={t.key}
                hidden={hidden}
                preview={t.preview}
                onKeep={() =>
                  update((s) => patchKey(s, t.id, { preview: false }))
                }
                onRenamed={(to) => {
                  renameKey(t, to);
                  onKeysChanged(c.id);
                }}
                onDeleted={() => {
                  closeTab(t.id);
                  onKeysChanged(c.id);
                }}
                onKeysChanged={() => onKeysChanged(c.id)}
                host={host}
              />
            );
          }
          if (t.kind === "panel") {
            const Panel = PANELS[t.panel];
            return (
              <div key={t.id} className="panel-pane" hidden={hidden}>
                {Panel ? (
                  <PanelRefresh.Provider value={registerFor(t.id)}>
                    <Panel
                      conn={c}
                      db={t.db}
                      props={t.props}
                      active={!hidden}
                      host={host}
                      font={resultsFont}
                      onDirty={(d) => onDirty(t.id, d)}
                    />
                  </PanelRefresh.Provider>
                ) : (
                  <p className="placeholder">
                    {tr("tabs.unknownPanel", { panel: t.panel })}
                  </p>
                )}
              </div>
            );
          }
          if (c.kind === "redis") {
            return (
              <RedisCli
                key={t.id}
                tabId={t.id}
                conn={c}
                db={redisDb(c, t.db)}
                hidden={hidden}
                font={resultsFont}
                onDb={onDb}
                onRan={onCliRan}
                historyOpen={historyOpen}
                onToggleHistory={toggleHistory}
                host={host}
                history={
                  historyOpen && !hidden ? (
                    <HistorySide
                      conn={c}
                      width={historyWidth}
                      onWidth={setHistoryWidth}
                      host={host}
                      onInsert={(text) => setCliInput(t.id, text, true)}
                      onClose={closeHistory}
                    />
                  ) : null
                }
              />
            );
          }
          return (
            <QueryPane
              key={t.id}
              tab={t}
              conn={c}
              hidden={hidden}
              dark={dark}
              editorOptions={editorOptions}
              font={resultsFont}
              // Hidden panes keep their props while another one is resized.
              resultsHeight={hidden ? RESULTS.initial : resultsHeight}
              onResizeResults={setResultsHeight}
              onMount={onMount}
              historyOpen={historyOpen}
              historyWidth={historyWidth}
              onHistoryWidth={setHistoryWidth}
              onHistoryClose={closeHistory}
              onToggleHistory={toggleHistory}
              onInsert={insertAtCaret}
              continueOnError={continueOnError}
              onToggleContinue={onToggleContinue}
              onRun={onRun}
              onRunAll={onRunAll}
              onExplain={onExplain}
              onStop={onStop}
              onDirty={onDirty}
              onRerun={onRerun}
              onShow={onShow}
              onPage={onPage}
              onSize={onSize}
              onCount={onCount}
              onDb={onDb}
              onSchema={onSchema}
              onKeep={onKeep}
              onFinish={onFinish}
              host={host}
            />
          );
        })}
        {state.tabs.length === 0 && (
          <div className="empty">
            <h1>DBique</h1>
            {conn ? (
              <>
                <p>{tr("tabs.noneOpen")}</p>
                <button
                  type="button"
                  className="btn primary"
                  onClick={() => openQuery(conn.id, db ?? undefined)}
                >
                  <Icon name="plus" />
                  {tr("tabs.new")}
                </button>
              </>
            ) : (
              <p>{tr("tabs.noneConn")}</p>
            )}
          </div>
        )}
      </div>

      {aiOpen && (
        <Splitter
          label={tr("ai.resizePanel")}
          orientation="vertical"
          pane="after"
          size={aiWidth}
          onResize={setAiWidth}
          {...AI_PANEL}
        />
      )}
      {/* Stays mounted while hidden so chats and in-flight requests survive. */}
      <AiPanel
        conn={aiConn}
        db={aiDb}
        host={host}
        settings={aiSettings}
        width={aiWidth}
        hidden={!aiOpen}
        // Never run here: the user reviews the inserted query and runs it.
        onInsert={(query) => aiConn && putQuery(aiConn.id, query)}
        onRan={showRan}
        onOpenSettings={onOpenSettings}
      />
      {tabMenu && menuTab && (
        <ContextMenu
          x={tabMenu.x}
          y={tabMenu.y}
          items={tabMenuItems(menuTab)}
          onClose={closeTabMenu}
        />
      )}
    </section>
  );
}

function StripTab({
  selected,
  pinned,
  name,
  prod,
  title,
  icon,
  onSelect,
  onKeep,
  onClose,
  onMenu,
  children,
}: {
  selected: boolean;
  pinned: boolean;
  name: string;
  /** The connection is marked Production: a red dot on the icon. */
  prod: boolean;
  title: string;
  icon: ReactNode;
  onSelect: () => void;
  /** Present on a preview tab: double-clicking it keeps it. */
  onKeep?: () => void;
  onClose: () => void;
  /** Right-click, at the cursor. */
  onMenu: (x: number, y: number) => void;
  children: ReactNode;
}) {
  const t = useT();
  const ref = useRef<HTMLDivElement>(null);
  // A newly shown tab may sit beyond the strip's scrolled edge.
  useEffect(() => {
    if (selected) ref.current?.scrollIntoView({ block: "nearest" });
  }, [selected]);
  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: contextmenu bubbles up from the focused tab button, so the menu key and Shift+F10 work too.
    <div
      ref={ref}
      className={`tab${selected ? " selected" : ""}${pinned ? " pinned" : ""}`}
      onContextMenu={(e) => {
        e.preventDefault();
        onMenu(e.clientX, e.clientY);
      }}
    >
      <button
        type="button"
        role="tab"
        aria-selected={selected}
        aria-label={pinned ? name : undefined}
        className="tab-main"
        title={title}
        onClick={onSelect}
        onDoubleClick={onKeep}
        // Middle button: close, like a browser (and no autoscroll cursor).
        onMouseDown={(e) => e.button === 1 && e.preventDefault()}
        onAuxClick={(e) => {
          if (e.button === 1) onClose();
        }}
      >
        <span className="tab-icon">
          {icon}
          {prod && (
            <span
              className="tab-prod"
              role="img"
              aria-label={t("conn.badge.prod")}
              title={t("conn.badge.prodTitle")}
            />
          )}
        </span>
        {!pinned && children}
      </button>
      {/* A pinned tab shows its icon only; Ctrl+W, the menu and a middle click still close it. */}
      {!pinned && (
        <IconButton
          icon="close"
          label={t("tabs.closeTab", { name })}
          onClick={onClose}
        />
      )}
    </div>
  );
}

const QueryPane = memo(function QueryPane({
  tab,
  conn,
  hidden,
  dark,
  editorOptions,
  font,
  resultsHeight,
  onResizeResults,
  onMount,
  onDirty,
  onRerun,
  onShow,
  onPage,
  onSize,
  onCount,
  onDb,
  onSchema,
  onKeep,
  onFinish,
  historyOpen,
  historyWidth,
  onHistoryWidth,
  onHistoryClose,
  onToggleHistory,
  onInsert,
  continueOnError,
  onToggleContinue,
  onRun,
  onRunAll,
  onExplain,
  onStop,
  host,
}: {
  tab: QueryTab;
  conn: Connection;
  hidden: boolean;
  dark: boolean;
  editorOptions: editor.IStandaloneEditorConstructionOptions;
  font: PanelFont;
  resultsHeight: number;
  onResizeResults: (height: number) => void;
  onMount: (
    tabId: string,
    ed: editor.IStandaloneCodeEditor,
    monaco: Monaco,
    kind: Kind,
  ) => void;
  onDirty: (tabId: string, dirty: boolean) => void;
  onRerun: (tabId: string) => void;
  /** Another result (or the log) of the run was picked. */
  onShow: (tabId: string, index: number) => void;
  /** Page controls of the shown result. */
  onPage: (tabId: string, page: number) => void;
  onSize: (tabId: string, size: number) => void;
  onCount: (tabId: string) => Promise<void>;
  /** The header's database chip picked `db` for the tab. */
  onDb: (tabId: string, db: string) => void;
  /** PostgreSQL: the schema chip picked `schema` (null: the server's) in `db`. */
  onSchema: (tabId: string, db: string, schema: string | null) => void;
  /** The Keep session toggle (PostgreSQL, SQLite). */
  onKeep: (tabId: string, keep: boolean) => void;
  /** Kept session: Commit (`true`) or Rollback of its open transaction. */
  onFinish: (tabId: string, commit: boolean) => void;
  /** The history panel beside the editor. */
  historyOpen: boolean;
  historyWidth: number;
  onHistoryWidth: (width: number) => void;
  onHistoryClose: () => void;
  onToggleHistory: () => void;
  /** Puts text at the editor's caret without running it. */
  onInsert: (tabId: string, text: string) => void;
  /** Header controls: the run commands take the tab's id. */
  continueOnError: boolean;
  onToggleContinue: () => void;
  onRun: (tabId: string) => void;
  onRunAll: (tabId: string) => void;
  onExplain: (tabId: string) => void;
  onStop: (tabId: string) => void;
  host: Host;
}) {
  const db = tab.db ?? homeDb(conn) ?? undefined;
  const { run } = tab;
  const set = run.sets[run.shown];
  const tabDirty = useCallback(
    (isDirty: boolean) => onDirty(tab.id, isDirty),
    [onDirty, tab.id],
  );
  const tr = useT();
  // The completion provider asks this tab what it queries.
  useEffect(() => {
    setCompletionTarget(tab.id, {
      connId: conn.id,
      kind: conn.kind,
      db: db ?? null,
      schema: tab.schema ?? null,
    });
    return () => setCompletionTarget(tab.id, null);
  }, [tab.id, conn.id, conn.kind, db, tab.schema]);
  // MongoDB collection and field names are written inside strings, so suggestions open there too.
  const options = useMemo(
    () =>
      conn.kind === "mongodb"
        ? {
            ...editorOptions,
            quickSuggestions: { other: true, comments: false, strings: true },
          }
        : editorOptions,
    [conn.kind, editorOptions],
  );
  // Read-only while a run or page load is out: its result replaces the grid and would drop edits.
  // Nor when it depends on its script's session: the reload after applying would not reproduce it.
  // Nor while a kept session holds a transaction: Apply runs on another connection, which does
  // not see what the transaction changed and would wait for the locks it holds.
  const held = tab.keep === true && tab.txn === true;
  const found = useResultEditing(
    set && !run.error && !run.running && !set.sessionBound && !held
      ? { conn, ...originOf(set, db), result: set.result, host }
      : null,
    tabDirty,
  );
  const support = held
    ? { readOnly: tr("pgsession.txnReadOnly") }
    : found.support;
  const editing = held ? null : found.editing;
  return (
    <div className="query-pane" hidden={hidden}>
      <div className="query-main">
        <div className="editor-card">
          <EditorHeader
            conn={conn}
            db={queryDbName(tab, conn)}
            // A SQLite connection is one file: there is no other database to pick.
            picker={
              conn.kind === "sqlite"
                ? undefined
                : {
                    host,
                    busy: run.running,
                    onPick: (name) => onDb(tab.id, name),
                  }
            }
            schema={
              conn.kind === "postgres"
                ? {
                    host,
                    busy: run.running,
                    db: queryDbName(tab, conn),
                    schema: tab.schema ?? null,
                    onPick: (schema) =>
                      onSchema(tab.id, queryDbName(tab, conn), schema),
                  }
                : undefined
            }
            session={
              RUNNERS[conn.kind].session
                ? {
                    keep: tab.keep === true,
                    busy: run.running,
                    txn: tab.txn === true,
                    onKeep: (on) => onKeep(tab.id, on),
                    onFinish: (commit) => onFinish(tab.id, commit),
                  }
                : undefined
            }
          >
            <RunButton
              kind={conn.kind}
              runner={RUNNERS[conn.kind]}
              running={run.running}
              continueOnError={continueOnError}
              onRun={() => onRun(tab.id)}
              onRunAll={() => onRunAll(tab.id)}
              onExplain={() => onExplain(tab.id)}
              onStop={() => onStop(tab.id)}
              onToggleContinue={onToggleContinue}
            >
              <HistoryToggle open={historyOpen} onToggle={onToggleHistory} />
            </RunButton>
          </EditorHeader>
          <div className="editor">
            <Editor
              // With fixedOverflowWidgets, Monaco puts the right-click menu beside .monaco-editor, out of
              // reach of its theme colors; on the container it inherits them (monaco-editor#5511).
              className="monaco-component"
              path={tab.id}
              language={LANGUAGE[conn.kind]}
              theme={editorTheme(dark)}
              options={options}
              onMount={(ed, monaco) => onMount(tab.id, ed, monaco, conn.kind)}
            />
          </div>
        </div>
        <Splitter
          label={tr("run.resizeResults")}
          orientation="horizontal"
          pane="after"
          size={resultsHeight}
          onResize={onResizeResults}
          {...RESULTS}
        />
        <div className="results" style={{ height: resultsHeight }}>
          {run.multi && (
            <ResultTabs run={run} onShow={(i) => onShow(tab.id, i)} />
          )}
          <ResultArea
            run={run}
            font={font}
            conn={conn}
            db={db}
            host={host}
            inTransaction={held}
            target={targetOf(tab, conn, db ?? null)}
            editing={editing}
            readOnly={
              support && "readOnly" in support ? support.readOnly : undefined
            }
            onShow={(i) => onShow(tab.id, i)}
            onPage={(page) => onPage(tab.id, page)}
            onSize={(size) => onSize(tab.id, size)}
          />
          {set?.sessionBound && !run.error ? (
            <div className="result-bar pager">
              <span className="muted">{tr("run.sessionBound")}</span>
            </div>
          ) : (
            set?.result.paging &&
            !set.result.documents &&
            !run.error && (
              <Pager
                set={set}
                busy={run.running}
                onPage={(page) => onPage(tab.id, page)}
                onSize={(size) => onSize(tab.id, size)}
                onCount={
                  RUNNERS[conn.kind].count ? () => onCount(tab.id) : undefined
                }
              />
            )
          )}
          {editing && (
            <EditBar
              editing={editing}
              conn={conn}
              host={host}
              active={!hidden}
              onApplied={() => onRerun(tab.id)}
            />
          )}
        </div>
      </div>
      {historyOpen && !hidden && (
        <HistorySide
          conn={conn}
          width={historyWidth}
          onWidth={onHistoryWidth}
          host={host}
          onInsert={(text) => onInsert(tab.id, text)}
          onClose={onHistoryClose}
        />
      )}
    </div>
  );
});

/**
 * What the result tools (editing, menus, export) read: a MongoDB result's own command and
 * database, whatever syntax the statement was written in, else the statement's text and the
 * database it ran in (a script may have moved the tab on with `use`).
 */
function originOf(set: ResultSet, db: string | undefined) {
  const origin = set.result.mongo;
  return {
    query: origin?.command ? JSON.stringify(origin.command) : set.sql,
    db: origin?.database ?? set.db ?? db,
  };
}

function ResultArea({
  run,
  font,
  conn,
  db,
  host,
  inTransaction,
  target,
  editing,
  readOnly,
  onShow,
  onPage,
  onSize,
}: {
  run: Run;
  font: PanelFont;
  conn: Connection;
  db?: string;
  host: Host;
  /** A transaction is open on the tab's kept session: its uncommitted rows are visible there only. */
  inTransaction: boolean;
  /** Where the tab runs: a SQLite export runs on its kept session. */
  target: RunTarget;
  /** Present when the result can be edited in place. */
  editing: Editing | null;
  /** Why the shown result cannot be edited. */
  readOnly?: string;
  onShow: (index: number) => void;
  /** Page controls of a paged MongoDB result. */
  onPage: (page: number) => void;
  onSize: (size: number) => void;
}) {
  const t = useT();
  useKeymap();
  const status = (omitRows = false) => (
    <ResultStatus
      run={run}
      readOnly={readOnly}
      editable={editing !== null}
      omitRows={omitRows}
    />
  );
  // The grid and the document list carry the status at the right end of their own toolbar; the
  // other views get a bar that holds only it.
  const bar = (
    <div className="result-bar">
      <span className="spacer" />
      {status()}
    </div>
  );
  if (run.error) {
    return (
      <>
        {bar}
        <ErrorBox error={run.error} />
      </>
    );
  }
  if (run.shown === LOG) {
    return (
      <>
        {bar}
        <RunLog run={run} onShow={onShow} />
      </>
    );
  }
  const set = run.sets[run.shown];
  if (!set) {
    // Running and cancelled are in the bar already; before the first run it would only say "Ready".
    return (
      <>
        {(run.running || run.cancelled || run.rolledBack || run.lost) && bar}
        {!run.running && !run.cancelled && (
          <p className="placeholder">
            {keysOf(editorAction(conn.kind, "run"))
              ? t("run.hint", { keys: keysOf(editorAction(conn.kind, "run")) })
              : t("run.hintButton")}
          </p>
        )}
      </>
    );
  }
  const { result, sql: query } = set;
  const origin = originOf(set, db);
  if (result.documents) {
    return (
      <DocumentView
        result={result}
        font={font}
        conn={conn}
        db={origin.db}
        query={origin.query}
        host={host}
        editing={editing}
        status={status(true)}
        paging={
          result.paging
            ? {
                ...result.paging,
                total: set.total,
                totalKind: set.totalKind,
                busy: run.running,
                onPage,
                onSize,
              }
            : undefined
        }
      />
    );
  }
  if (result.columns.length === 0) {
    return (
      <>
        {bar}
        <p className="placeholder">
          {result.affected != null
            ? t("run.executedAffected", { n: result.affected })
            : t("run.executed")}
        </p>
      </>
    );
  }
  // Same columns of the same statement keep their resized widths across re-runs and pages.
  const grid = ENGINE_MENUS[conn.kind].grid;
  const { paging } = result;
  return (
    <ResultGrid
      key={`${set.statement}\0${result.columns.join("\0")}`}
      result={result}
      font={font}
      status={status()}
      rowOffset={paging ? paging.page * paging.pageSize : 0}
      onWheelPage={
        paging && !run.running && !set.sessionBound
          ? (by) => {
              if (by > 0 ? paging.hasMore : paging.page > 0)
                onPage(paging.page + by);
            }
          : undefined
      }
      edit={gridEdit(editing, host)}
      menu={(at) =>
        joinGroups(
          gridEditEntries(editing, at),
          grid?.({ ...at, conn, db: origin.db, query, result, host }) ?? [],
        )
      }
      // Export reruns the statement through the engine's exporter. SQLite's runs on the tab's
      // kept session; PostgreSQL's reads on another connection, which does not see what a kept
      // transaction changed, so it waits for that to end.
      source={
        set.sessionBound || (inTransaction && conn.kind !== "sqlite")
          ? undefined
          : {
              conn,
              db: origin.db,
              schema: set.schema,
              query,
              host,
              keep: target.keep,
              resumed: target.resumed,
            }
      }
    />
  );
}
