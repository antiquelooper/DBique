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
import { invalidateSchema } from "../lib/complete/cache";
import { changesSchema } from "../lib/complete/ddl";
import type { Editing } from "../lib/editing";
import { bindEditorKeys } from "../lib/editorKeys";
import type { PanelFont } from "../lib/fonts";
import { formatMongo, formatSql } from "../lib/format";
import { historyEntries, recordHistory } from "../lib/history";
import type { Host, PanelSpec } from "../lib/host";
import { type Label, labelText, t, useT } from "../lib/i18n";
import {
  type ActionId,
  actionOf,
  editorAction,
  keysOf,
  tip,
  useKeymap,
} from "../lib/keymap";
import { confirmWrite } from "../lib/protect";
import {
  cliInput,
  forgetCli,
  requestCli,
  setCliInput,
} from "../lib/redisCli/store";
import { type EngineRunner, type Range, RUNNERS } from "../lib/run";
import {
  buildRun,
  IDLE,
  LOG,
  type ResultSet,
  type Run,
  singleRun,
  withPage,
  withTotal,
} from "../lib/run/model";
import { tellApart, where } from "../lib/tabNames";
import {
  type CloseMode,
  closeSet,
  type SavedTab,
  type SavedTabs,
  setPinned,
  type TabInfo,
} from "../lib/tabsStore";
import { useDark } from "../lib/theme";
import type {
  AiSettings,
  AppError,
  CommandInfo,
  Connection,
  Kind,
  ObjectNode,
  QueryResult,
} from "../lib/types";
import {
  databaseOf,
  KIND_LABEL,
  redisDb,
  starterQuery,
  toAppError,
} from "../lib/util";
import {
  editorFamily,
  editorTheme,
  getQueryText,
  insertQueryText,
  LANGUAGE,
  setCompletionTarget,
  setQueryText,
} from "../monaco";
import { AiPanel } from "./ai/AiPanel";
import { ContextMenu, type MenuEntry } from "./ContextMenu";
import { ConnBadges } from "./connections/ConnBadges";
import { HISTORY_PANEL, HistorySide } from "./HistoryPanel";
import { EngineIcon, Icon, IconButton, KeyType } from "./Icon";
import { ErrorBox } from "./Modal";
import { ENGINE_MENUS, joinGroups } from "./menus";
import { PANELS } from "./panels";
import { SchemaDiff, sideLabel } from "./panels/mysql/SchemaDiff";
import { RedisCli } from "./panels/redis/RedisCli";
import { RedisKeyView } from "./panels/redis/RedisKeyView";
import { PanelRefresh } from "./panels/refresh";
import { RunButton } from "./RunButton";
import { DocumentView } from "./results/DocumentView";
import {
  EditBar,
  gridEdit,
  gridEditEntries,
  useResultEditing,
} from "./results/EditBar";
import { ResultGrid } from "./results/ResultGrid";
import { Pager, ResultTabs, RunLog, rowsText } from "./results/RunResults";
import { type SplitSize, Splitter, useStored } from "./Splitter";
import { trackStatement } from "./statementHighlight";
import { TabList } from "./TabList";

/** One side of a schema comparison: a database, or one table or view of it. */
export interface DiffSide {
  connId: string;
  db: string;
  table?: string;
}

export interface WorkspaceHandle {
  /** Shows a connection's most recent query tab, or opens one (in `newDb`). No-op while a tab of it is shown. */
  focusConnection: (connId: string, newDb?: string) => void;
  /** Picks `db` in the tree. The shown query tab of the connection stays shown and moves to `db`, unless it was opened from a table or collection (it keeps its database). From another connection's tab: its most recent plain query tab moves to `db` and is shown, else a new one opens in `db`. */
  setDb: (connId: string, db: string) => void;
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
  /** Opens kept tabs whose connections still exist. */
  restore: (saved: SavedTabs) => void;
}

/** Editor text and the model behind it live in Monaco (keyed by `id`), not here. */
interface QueryTab {
  kind: "query";
  id: string;
  connId: string;
  /** Current database; unset follows the connection's default. */
  db?: string;
  /** Tabs opened from a table/collection are named after it; the others after their connection. */
  title: string | null;
  /** Which object `title` came from, so opening it again shows this tab. */
  object: string | null;
  /** Numbers a connection's unnamed tabs ("orders 2"). */
  seq: number;
  run: Run;
}

interface KeyTab {
  kind: "key";
  id: string;
  connId: string;
  db: string;
  key: string;
  /** TYPE from the tree, for the tab's badge. */
  type: string | null;
  /** Shown in italics; the next key opened as a preview takes its place, until editing or double-clicking keeps it. */
  preview: boolean;
}

interface DiffTab {
  kind: "diff";
  id: string;
  left: DiffSide;
  right: DiffSide;
}

interface PanelTab {
  kind: "panel";
  id: string;
  connId: string;
  db?: string;
  title: Label;
  panel: string;
  props: Record<string, unknown>;
}

/** Pinned tabs sit at the left, show only their icon and stay through bulk closes. */
type Tab = (QueryTab | KeyTab | DiffTab | PanelTab) & { pinned?: boolean };

interface State {
  tabs: Tab[];
  /** Id of the shown tab; null = none open. */
  active: string | null;
  /** Tab ids, most recently shown first. */
  recent: string[];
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
 * tooltip. `base`, `conn` and `db` let tabs that share a name be told apart (`tellApart`).
 */
interface TabEntry {
  name: string;
  title: string;
  icon: ReactNode;
  label: ReactNode;
  base: string;
  conn?: string;
  db?: string;
}

let nextTab = 0;
const keyTabId = (connId: string, db: string, key: string) =>
  `key\0${connId}\0${db}\0${key}`;
const diffTabId = (left: DiffSide, right: DiffSide) =>
  `diff\0${left.connId}\0${left.db}\0${left.table ?? ""}\0${right.connId}\0${right.db}\0${right.table ?? ""}`;

/** The connection a query or key tab belongs to; a comparison tab has two, so none. */
const connOf = (t: Tab | undefined) =>
  t && t.kind !== "diff" ? t.connId : undefined;

const tabConnIds = (t: Tab) =>
  t.kind === "diff" ? [t.left.connId, t.right.connId] : [t.connId];

const find = (s: State, id: string | null) => s.tabs.find((t) => t.id === id);

const show = (s: State, id: string): State => ({
  ...s,
  active: id,
  recent: [id, ...s.recent.filter((r) => r !== id)],
});

const add = (s: State, tab: Tab): State =>
  show({ ...s, tabs: [...s.tabs, tab] }, tab.id);

const patchKey = (s: State, id: string, patch: Partial<KeyTab>): State => ({
  ...s,
  tabs: s.tabs.map((t) =>
    t.id === id && t.kind === "key" ? { ...t, ...patch } : t,
  ),
});

/** Shows a key's tab: the open one (pinned unless this is a preview), else the connection's preview tab, replaced in place, else a new tab. */
function showKey(s: State, tab: KeyTab): State {
  const open = find(s, tab.id);
  if (open) {
    const keep = open.kind === "key" && open.preview && !tab.preview;
    return show(keep ? patchKey(s, tab.id, { preview: false }) : s, tab.id);
  }
  const old = s.tabs.find(
    (t) => t.kind === "key" && t.preview && t.connId === tab.connId,
  );
  if (!tab.preview || !old) return add(s, tab);
  return show(
    {
      ...s,
      tabs: s.tabs.map((t) => (t === old ? tab : t)),
      recent: s.recent.filter((r) => r !== old.id),
    },
    tab.id,
  );
}

/** Closing the shown tab shows the nearest tab to its right that stays, else the nearest on its left. */
function remove(s: State, ids: string[]): State {
  const gone = new Set(ids);
  const rest = {
    ...s,
    tabs: s.tabs.filter((t) => !gone.has(t.id)),
    recent: s.recent.filter((r) => !gone.has(r)),
  };
  if (s.active === null || !gone.has(s.active)) return rest;
  const i = s.tabs.findIndex((t) => t.id === s.active);
  const next =
    s.tabs.slice(i + 1).find((t) => !gone.has(t.id)) ??
    s.tabs
      .slice(0, i)
      .reverse()
      .find((t) => !gone.has(t.id));
  return next ? show(rest, next.id) : { ...rest, active: null };
}

/** Pins or unpins a tab (pinning a preview key tab also keeps it); pinned tabs go left. */
const pin = (s: State, id: string, pinned: boolean): State => {
  const keep = pinned ? patchKey(s, id, { preview: false }) : s;
  return { ...s, tabs: setPinned(keep.tabs, id, pinned) };
};

/** A query tab's name in the strip: its title, else its connection (numbered when there are several). */
const queryLabel = (t: QueryTab, c: Connection) =>
  t.title ?? (t.seq > 1 ? `${c.name} ${t.seq}` : c.name);

/** The database a query tab runs in, as the tab strip and the editor bar name it. */
const queryDbName = (t: QueryTab, c: Connection) =>
  c.kind === "redis"
    ? `db${redisDb(c, t.db)}`
    : (t.db ?? c.database ?? "default");

const patchQuery = (s: State, id: string, patch: Partial<QueryTab>): State => ({
  ...s,
  tabs: s.tabs.map((t) =>
    t.id === id && t.kind === "query" ? { ...t, ...patch } : t,
  ),
});

/** The connection's query tab shown last. */
function recentQuery(s: State, connId: string): QueryTab | undefined {
  for (const id of s.recent) {
    const t = find(s, id);
    if (t?.kind === "query" && t.connId === connId) return t;
  }
}

/** Which result (or the log) a query tab shows. */
function shownOf(s: State, tabId: string): number {
  const tab = find(s, tabId);
  return tab?.kind === "query" ? tab.run.shown : LOG;
}

const RESULTS: SplitSize = { initial: 300, min: 60, max: 2000 };
const AI_PANEL: SplitSize = { initial: 360, min: 260, max: 900 };
/** Rows per page of a result when the user has not picked another size. */
const DEFAULT_PAGE_SIZE = 100;

/** The text of each statement `runner` finds in `text`. */
const slices = (text: string, runner: EngineRunner) =>
  runner.split(text).map((r: Range) => text.slice(r.start, r.end));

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
  onNewConnection,
  onOpenSettings,
  onActivate,
  onKeysChanged,
  onKeysTouched,
  onShowDb,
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
  onNewConnection: () => void;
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
  /** The hint above a Redis tab's results: make `db` the sidebar's database. */
  onShowDb: (connId: string, db: string) => void;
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
  const running = useRef(new Set<string>());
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
  const latest = useRef({ onKeysTouched, onShowDb });
  useEffect(() => {
    latest.current = { onKeysTouched, onShowDb };
  });
  const showDb = useCallback(
    (connId: string, name: string) => latest.current.onShowDb(connId, name),
    [],
  );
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
  const aiDb = tabConn ? (tabDb ?? tabConn.database) : db;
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

  // Tabs of a deleted connection go with it.
  useEffect(() => {
    const ids = new Set(connections.map((c) => c.id));
    for (const t of live.current.tabs) {
      if (!tabConnIds(t).every((id) => ids.has(id))) {
        update((s) => remove(s, [t.id]));
      }
    }
  }, [connections, update]);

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
    const seqs = live.current.tabs.flatMap((t) =>
      t.kind === "query" && t.connId === connId && t.title === null
        ? [t.seq]
        : [],
    );
    const tab: QueryTab = {
      kind: "query",
      id: `q${++nextTab}`,
      connId,
      db: queryDb,
      title,
      object,
      seq: Math.max(0, ...seqs) + 1,
      run: IDLE,
    };
    // A table's tab shows a result, so only blank tabs ask for the cursor.
    wantFocus.current = title === null ? tab.id : null;
    update((s) => add(s, tab));
    return tab;
  };

  /** The tab to put a query in: the shown one, else the connection's most recent, else a new one. */
  const queryTabFor = (connId: string, queryDb?: string): QueryTab => {
    const s = live.current;
    const cur = find(s, s.active);
    const tab =
      cur?.kind === "query" && cur.connId === connId
        ? cur
        : recentQuery(s, connId);
    if (!tab) return openQuery(connId, queryDb);
    update((s) =>
      show(
        queryDb === undefined ? s : patchQuery(s, tab.id, { db: queryDb }),
        tab.id,
      ),
    );
    return tab;
  };

  /** Adds `text` to a query tab, keeping what it has, and shows it. Nothing runs: the user reviews it first. A Redis tab's command line takes it in place of what is typed. */
  const putQuery = (connId: string, text: string, queryDb?: string) => {
    const c = connById(connId);
    if (!c) return;
    const tab = queryTabFor(connId, queryDb);
    if (c.kind === "redis") setCliInput(tab.id, text, true);
    else insertQueryText(tab.id, c.kind, text);
    wantFocus.current = tab.id;
  };

  /** Unapplied result edits would be lost: ask first. Tabs without any just go ahead. */
  const discardOk = async (tabId: string, action: string) =>
    !dirty.current.has(tabId) ||
    host.confirm({
      title: t("run.discardTitle"),
      message: t("run.discardMessage"),
      confirmLabel: action,
    });

  /** Stops what a tab runs, if it runs and the engine can stop it. */
  const stop = (tabId: string) => {
    const tab = find(live.current, tabId);
    const c = tab?.kind === "query" ? connById(tab.connId) : undefined;
    const requestId = tab?.kind === "query" ? tab.run.requestId : undefined;
    if (!c || !requestId) return;
    RUNNERS[c.kind]
      .cancel?.(c.id, requestId)
      .catch((e) => host.notify(toAppError(e).message, "error"));
  };

  /** Closes tabs after one question about any with unapplied changes; each is remembered for Ctrl+Shift+T. */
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
    // Tabs may have opened or closed while the question was open.
    const tabs = ids.flatMap((id) => find(live.current, id) ?? []);
    for (const tab of tabs) {
      // The result is not worth keeping; the editor text is.
      const kept: Closed =
        tab.kind === "query"
          ? {
              tab: { ...tab, run: IDLE },
              text: textOf(tab.id, connById(tab.connId)?.kind),
            }
          : { tab };
      closed.current = [kept, ...closed.current].slice(0, MAX_CLOSED);
      // A query left running in a closed tab would only hold its connection.
      stop(tab.id);
      forgetCli(tab.id);
      dirty.current.delete(tab.id);
      running.current.delete(tab.id);
      refreshers.current.delete(tab.id);
      registers.current.delete(tab.id);
    }
    update((s) =>
      remove(
        s,
        tabs.map((t) => t.id),
      ),
    );
  };
  const closeTab = (id: string) => closeTabs([id]);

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

  /** A command ran in a Redis tab's CLI: the tab follows its `SELECT`, and the sidebar learns what it did to keys. */
  const onCliRan = useCallback(
    (tabId: string, at: string, info: CommandInfo) => {
      const tab = find(live.current, tabId);
      if (tab?.kind !== "query") return;
      const { select } = info;
      if (select !== null) update((s) => patchQuery(s, tabId, { db: select }));
      latest.current.onKeysTouched(tab.connId, at, info);
    },
    [update],
  );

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
    if (owner && !(await confirmWrite(host, owner, statements.join(";\n"))))
      return;
    // The tab may have changed while the question was open.
    const tab = find(live.current, tabId);
    if (tab?.kind !== "query" || running.current.has(tabId)) return;
    const target = runnerFor(tab);
    if (!target) return;
    const { c, runner } = target;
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
      // What ran goes to the history and, if it changed the schema, out of the completion cache.
      recordHistory(
        c.id,
        historyEntries(
          statements,
          res,
          startedAt,
          tab.db ?? c.database ?? null,
        ),
      );
      if (statements.some((s) => changesSchema(c.kind, s))) {
        invalidateSchema(c.id);
      }
      run = buildRun(statements, res);
      // Where each statement ran: MongoDB reports a `use`, MySQL's is read from its text.
      const dbs = [tab.db ?? c.database ?? null];
      res.outcomes.forEach((o, i) => {
        const used = o.status === "ok" ? runner.selects?.(statements[i]) : null;
        dbs.push(o.result?.mongo?.select ?? used ?? dbs[i]);
      });
      run.sets = run.sets.map((set) => ({ ...set, db: dbs[set.statement] }));
      const last = dbs[dbs.length - 1];
      if (last && last !== dbs[0]) moved = last;
    } catch (e) {
      // Nothing ran (no connection, no such database).
      run = { ...IDLE, error: toAppError(e) };
    }
    running.current.delete(tabId);
    update((s) => patchQuery(s, tabId, moved ? { run, db: moved } : { run }));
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
    if (selection && !selection.isEmpty()) {
      return slices(model.getValueInRange(selection), runner);
    }
    const text = model.getValue();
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

  /** Lays out the selection, or the whole editor, as one undoable edit; SQL it cannot parse stays. */
  const format = (tabId: string, kind: Kind) => {
    const ed = editors.current.get(tabId);
    const model = ed?.getModel();
    if (!ed || !model) return;
    const selection = ed.getSelection();
    const range =
      selection && !selection.isEmpty() ? selection : model.getFullModelRange();
    const source = model.getValueInRange(range);
    const out =
      kind === "mongodb" ? { text: formatMongo(source) } : formatSql(source);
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
  // Monaco keeps the actions registered at mount; route them to the latest closures.
  const toggleHistory = () => setHistoryOpen((open) => !open);
  const commands = useRef({
    execute,
    executeAll,
    explain,
    format,
    stop,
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
          case "mongodb.run":
            return commands.current.execute(tabId);
          case "mysql.runAll":
          case "mongodb.runAll":
            return commands.current.executeAll(tabId);
          case "mysql.explain":
          case "mongodb.explain":
            return commands.current.explain(tabId);
          case "mysql.format":
          case "mongodb.format":
            return commands.current.format(tabId, kind);
          case "mysql.stop":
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

  /** An approved AI run finished: show it in the connection's query tab, without leaving another connection's. */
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
    if (!tab) {
      if (!here) return;
      tab = openQuery(connId);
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
    update((s) =>
      patchQuery(here ? show(s, id) : s, id, {
        run: singleRun(query, outcome),
      }),
    );
  };

  useImperativeHandle(ref, () => ({
    focusConnection: (connId, newDb) => {
      const s = live.current;
      const cur = find(s, s.active);
      if (connOf(cur) === connId) return;
      const tab = recentQuery(s, connId);
      if (tab) update((s) => show(s, tab.id));
      else openQuery(connId, newDb);
    },
    setDb: (connId, name) => {
      const s = live.current;
      const cur = find(s, s.active);
      if (cur?.kind === "query" && cur.connId === connId) {
        if (cur.object === null)
          update((s) => patchQuery(s, cur.id, { db: name }));
        return;
      }
      const plain = s.recent
        .map((id) => find(s, id))
        .find(
          (t): t is QueryTab =>
            t?.kind === "query" && t.connId === connId && t.object === null,
        );
      if (plain)
        update((s) => show(patchQuery(s, plain.id, { db: name }), plain.id));
      else openQuery(connId, name);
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
        tab = openQuery(c.id, objectDb, node.name, object);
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
    snapshot: () => {
      const s = live.current;
      const tabs = s.tabs.map((t): SavedTab => {
        const pinned = t.pinned === true;
        if (t.kind === "query") {
          return {
            kind: "query",
            pinned,
            connId: t.connId,
            db: t.db,
            title: t.title,
            object: t.object,
            seq: t.seq,
            text: textOf(t.id, connById(t.connId)?.kind),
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
        : (tab.db ?? c?.database ?? undefined);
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

  const renameTab = async (tab: QueryTab, c: Connection) => {
    const values = await host.prompt({
      title: tr("tabs.renameTitle"),
      message: tr("tabs.renameHint"),
      fields: [
        {
          name: "title",
          label: tr("tabs.renameLabel"),
          value: queryLabel(tab, c),
        },
      ],
    });
    if (values) {
      update((s) =>
        patchQuery(s, tab.id, { title: values.title.trim() || null }),
      );
    }
  };

  const duplicateTab = (
    tab: Extract<Tab, { kind: "query" }>,
    c: Connection,
  ) => {
    const copy = openQuery(tab.connId, tab.db, tab.title);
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
          ? { ...tab, id: `q${++nextTab}`, pinned: undefined }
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
        "mongodb.stop": stopRunning,
      },
    };
  });
  const root = useRef<HTMLElement>(null);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // Not while Settings or Help cover the workspace, or a dialog is open. A key an editor or
      // the CLI input already took (defaultPrevented) is theirs.
      if (
        e.defaultPrevented ||
        root.current?.closest("[hidden]") ||
        document.querySelector("dialog[open]")
      ) {
        return;
      }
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
        { label: tr("tabs.rename"), onSelect: () => renameTab(tab, c) },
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
        base: name,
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
        base: t.key,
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
        base: title,
        conn: c.name,
        db: t.db,
      };
    }
    const label = queryLabel(t, c);
    const db = queryDbName(t, c);
    return {
      name: label,
      title: `${label}\n${c.name} · ${db}`,
      icon: <EngineIcon kind={c.kind} />,
      label: <span className="tab-label">{label}</span>,
      // Unnamed tabs of one connection ("dev", "dev 2") are told apart by their database.
      base: t.title ?? c.name,
      conn: c.name,
      db,
    };
  };
  const entries = state.tabs.flatMap((t) => {
    const entry = tabEntry(t);
    return entry ? [{ tab: t, ...entry }] : [];
  });
  const apart = tellApart(
    entries.map((e) => ({
      id: e.tab.id,
      name: e.base,
      conn: e.conn,
      db: e.db,
    })),
  );

  const menuTab = tabMenu ? find(state, tabMenu.id) : undefined;

  return (
    <section className="workspace" ref={root}>
      <div className="workspace-main">
        <header className="toolbar">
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
                <Tab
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
                  {entry.label}
                  {meta && <span className="tab-meta">{meta}</span>}
                </Tab>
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
        </header>
        {activeTab?.kind === "query" && tabConn && (
          <div className="editor-bar">
            {tabConn.kind !== "redis" && (
              <>
                <RunButton
                  kind={tabConn.kind}
                  runner={RUNNERS[tabConn.kind]}
                  running={activeTab.run.running}
                  continueOnError={continueOnError}
                  onRun={() => execute(activeTab.id)}
                  onRunAll={() => executeAll(activeTab.id)}
                  onExplain={() => explain(activeTab.id)}
                  onStop={() => stop(activeTab.id)}
                  onToggleContinue={() => setContinueOnError(!continueOnError)}
                />
                <span className="bar-sep" />
              </>
            )}
            <IconButton
              icon="history"
              label={tip(tr("history.tip"), "common.history")}
              pressed={historyOpen}
              onClick={toggleHistory}
            />
            <span className="spacer" />
            <span className="editor-bar-conn">
              <EngineIcon kind={tabConn.kind} />
              <span className="editor-bar-conn-name">
                {tabConn.name} · {queryDbName(activeTab, tabConn)}
              </span>
            </span>
          </div>
        )}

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
                sidebarDb={c.id === conn?.id ? redisDb(c, db) : undefined}
                onShowDb={showDb}
                onRan={onCliRan}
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
              onInsert={insertAtCaret}
              onDirty={onDirty}
              onRerun={onRerun}
              onShow={onShow}
              onPage={onPage}
              onSize={onSize}
              onCount={onCount}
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
              <>
                <p>{tr("tabs.noneConn")}</p>
                <button
                  type="button"
                  className="btn primary"
                  onClick={onNewConnection}
                >
                  <Icon name="plus" />
                  {tr("shell.newConnection")}
                </button>
              </>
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
        onClose={() => setAiOpen(false)}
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

function Tab({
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
  /** The connection is marked Production: a red tab. */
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
      className={`tab${selected ? " selected" : ""}${pinned ? " pinned" : ""}${prod ? " prod" : ""}`}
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
        {icon}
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
  historyOpen,
  historyWidth,
  onHistoryWidth,
  onHistoryClose,
  onInsert,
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
  /** The history panel beside the editor. */
  historyOpen: boolean;
  historyWidth: number;
  onHistoryWidth: (width: number) => void;
  onHistoryClose: () => void;
  /** Puts text at the editor's caret without running it. */
  onInsert: (tabId: string, text: string) => void;
  host: Host;
}) {
  const db = tab.db ?? conn.database ?? undefined;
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
    });
    return () => setCompletionTarget(tab.id, null);
  }, [tab.id, conn.id, conn.kind, db]);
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
  const { support, editing } = useResultEditing(
    set && !run.error
      ? { conn, ...originOf(set, db), result: set.result, host }
      : null,
    tabDirty,
  );
  return (
    <div className="query-pane" hidden={hidden}>
      <div className="query-main">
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
          {editing && (
            <EditBar
              editing={editing}
              conn={conn}
              host={host}
              active={!hidden}
              onApplied={() => onRerun(tab.id)}
            />
          )}
          <ResultArea
            run={run}
            font={font}
            conn={conn}
            db={db}
            host={host}
            editing={editing}
            onShow={(i) => onShow(tab.id, i)}
            onPage={(page) => onPage(tab.id, page)}
            onSize={(size) => onSize(tab.id, size)}
          />
          {set?.result.paging && !set.result.documents && !run.error && (
            <Pager
              set={set}
              busy={run.running}
              onPage={(page) => onPage(tab.id, page)}
              onSize={(size) => onSize(tab.id, size)}
              onCount={
                RUNNERS[conn.kind].count ? () => onCount(tab.id) : undefined
              }
            />
          )}
        </div>
        <StatusBar
          run={run}
          conn={conn}
          readOnly={
            support && "readOnly" in support ? support.readOnly : undefined
          }
          editable={editing !== null}
        />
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
 * database, whatever syntax the statement was written in, else the statement's text and the tab's
 * database.
 */
function originOf(set: ResultSet, db: string | undefined) {
  const origin = set.result.mongo;
  return {
    query: origin?.command ? JSON.stringify(origin.command) : set.sql,
    db: origin?.database ?? db,
  };
}

function ResultArea({
  run,
  font,
  conn,
  db,
  host,
  editing,
  onShow,
  onPage,
  onSize,
}: {
  run: Run;
  font: PanelFont;
  conn: Connection;
  db?: string;
  host: Host;
  /** Present when the result can be edited in place. */
  editing: Editing | null;
  onShow: (index: number) => void;
  /** Page controls of a paged MongoDB result. */
  onPage: (page: number) => void;
  onSize: (size: number) => void;
}) {
  const t = useT();
  useKeymap();
  if (run.error) return <ErrorBox error={run.error} />;
  if (run.shown === LOG) return <RunLog run={run} onShow={onShow} />;
  const set = run.sets[run.shown];
  if (!set) {
    return (
      <p className="placeholder">
        {run.running
          ? t("run.running")
          : run.cancelled
            ? t("run.cancelled")
            : keysOf(editorAction(conn.kind, "run"))
              ? t("run.hint", { keys: keysOf(editorAction(conn.kind, "run")) })
              : t("run.hintButton")}
      </p>
    );
  }
  const { result, sql: query } = set;
  if (result.documents) {
    const origin = originOf(set, db);
    return (
      <DocumentView
        result={result}
        font={font}
        conn={conn}
        db={origin.db}
        query={origin.query}
        host={host}
        editing={editing}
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
      <p className="placeholder">
        {result.affected != null
          ? t("run.executedAffected", { n: result.affected })
          : t("run.executed")}
      </p>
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
      rowOffset={paging ? paging.page * paging.pageSize : 0}
      onWheelPage={
        paging && !run.running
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
          grid?.({ ...at, conn, db, query, result, host }) ?? [],
        )
      }
      source={{ conn, db, query, host }}
    />
  );
}

function StatusBar({
  run,
  conn,
  readOnly,
  editable,
}: {
  run: Run;
  conn: Connection;
  /** Why the shown result cannot be edited. */
  readOnly?: string;
  editable: boolean;
}) {
  const t = useT();
  const set = run.sets[run.shown];
  let state: ReactNode = t("run.ready");
  if (run.running) state = t("run.running");
  else if (run.error) state = <span className="danger">{t("run.failed")}</span>;
  else if (run.shown === LOG) {
    const ran = run.log.filter((e) => e.status !== "skipped");
    const failed = ran.filter((e) => e.status === "error").length;
    state = (
      <>
        <span>{t("run.statements", { n: ran.length })}</span>
        {failed > 0 && (
          <span className="danger">{t("run.failedN", { n: failed })}</span>
        )}
        <span>
          {t("run.ms", { n: ran.reduce((sum, e) => sum + e.elapsedMs, 0) })}
        </span>
      </>
    );
  } else if (set) {
    const { result } = set;
    const n = result.rows.length;
    state = (
      <>
        {result.columns.length > 0 && <span>{rowsText(n)}</span>}
        {result.affected != null && (
          <span>{t("run.affected", { n: result.affected })}</span>
        )}
        <span>{t("run.ms", { n: result.elapsedMs })}</span>
        {result.truncated && (
          <span className="warn">{t("run.truncated", { n })}</span>
        )}
        {editable && (
          <span title={t("run.editableTip")}>{t("run.editable")}</span>
        )}
        {readOnly && (
          <span className="muted" title={readOnly}>
            {t("run.readOnly")}
          </span>
        )}
      </>
    );
  } else if (run.cancelled) {
    state = <span className="warn">{t("run.cancelled")}</span>;
  }
  return (
    <footer
      className={conn.production ? "statusbar prod" : "statusbar"}
      role="status"
    >
      {state}
      <span className="spacer" />
      <ConnBadges conn={conn} />
      <span>
        {KIND_LABEL[conn.kind]} · {conn.host}:{conn.port}
      </span>
    </footer>
  );
}
