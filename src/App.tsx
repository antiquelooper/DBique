import { getCurrentWindow } from "@tauri-apps/api/window";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import "./App.css";
import appIcon from "../src-tauri/icons/128x128.png";
import { forgetChat } from "./components/ai/AiPanel";
import { ContextMenu } from "./components/ContextMenu";
import {
  ConnectionTree,
  type KeyEvent,
  type RevealRequest,
  refreshKey,
  type TreeActions,
} from "./components/connections/ConnectionTree";
import { Icon, IconButton } from "./components/Icon";
import { type KeepChoice, KeepTabsDialog } from "./components/KeepTabsDialog";
import { lazyComponent } from "./components/lazyComponent";
import { ConfirmDialog, ErrorBox, PromptDialog } from "./components/Modal";
import { type Notice, Notices } from "./components/Notices";
import { dumpErrorText } from "./components/panels/postgres/dumpErrors";
import { NewKeyDialog } from "./components/panels/redis/RedisKeyDialogs";
import { type SplitSize, Splitter, useStored } from "./components/Splitter";
import type { SectionId } from "./components/settings/SettingsScreen";
import {
  Workspace,
  type WorkspaceHandle,
} from "./components/workspace/Workspace";
import { api } from "./lib/api";
import { invalidateSchema } from "./lib/complete/cache";
import { fontVars, panelFont, useFonts } from "./lib/fonts";
import type { ConfirmOptions, Host, PromptOptions } from "./lib/host";
import { useT } from "./lib/i18n";
import {
  cancelFailed,
  cancelledText,
  failedOutcome,
  settleNotice,
} from "./lib/jobNotice";
import { IS_MAC, pressed, tip, useKeymap } from "./lib/keymap";
import { needsHostKey, trustHostKey } from "./lib/ssh";
import {
  loadTabs,
  restoreMode,
  saveTabs,
  setRestoreMode,
} from "./lib/tabsStore";
import type {
  AiSettings,
  AppError,
  CommandInfo,
  Connection,
  Folder,
  ImportPreview,
  ObjectNode,
  PgRestorePick,
  RestorePick,
  RestoreReport,
  Tree,
} from "./lib/types";
import { databaseOf, engineOf, homeDb, redisDb, toAppError } from "./lib/util";

// Screens and dialogs nobody sees at startup load on first open, keeping them out of the
// startup bundle.
const SettingsScreen = lazyComponent(() =>
  import("./components/settings/SettingsScreen").then((m) => m.SettingsScreen),
);
const HelpScreen = lazyComponent(() =>
  import("./components/HelpScreen").then((m) => m.HelpScreen),
);
const ConnectionDialog = lazyComponent(() =>
  import("./components/connections/ConnectionDialog").then(
    (m) => m.ConnectionDialog,
  ),
);
const ConnectionImportDialog = lazyComponent(() =>
  import("./components/connections/ConnectionImportDialog").then(
    (m) => m.ConnectionImportDialog,
  ),
);
const FolderDialog = lazyComponent(() =>
  import("./components/connections/FolderDialog").then((m) => m.FolderDialog),
);
const SchemaCompareDialog = lazyComponent(() =>
  import("./components/panels/mysql/SchemaCompareDialog").then(
    (m) => m.SchemaCompareDialog,
  ),
);
const PgSchemaCompareDialog = lazyComponent(() =>
  import("./components/panels/postgres/SchemaCompareDialog").then(
    (m) => m.SchemaCompareDialog,
  ),
);
const MysqlDumpDialog = lazyComponent(() =>
  import("./components/panels/mysql/MysqlDumpDialog").then(
    (m) => m.MysqlDumpDialog,
  ),
);
const MysqlRestoreDialog = lazyComponent(() =>
  import("./components/panels/mysql/MysqlRestoreDialog").then(
    (m) => m.MysqlRestoreDialog,
  ),
);
const PgDumpDialog = lazyComponent(() =>
  import("./components/panels/postgres/PgDumpDialog").then(
    (m) => m.PgDumpDialog,
  ),
);
const PgRestoreDialog = lazyComponent(() =>
  import("./components/panels/postgres/PgRestoreDialog").then(
    (m) => m.PgRestoreDialog,
  ),
);
const SqliteDumpDialog = lazyComponent(() =>
  import("./components/panels/sqlite/SqliteDumpDialog").then(
    (m) => m.SqliteDumpDialog,
  ),
);
const SqliteRestoreDialog = lazyComponent(() =>
  import("./components/panels/sqlite/SqliteRestoreDialog").then(
    (m) => m.SqliteRestoreDialog,
  ),
);

const SIDEBAR: SplitSize = { initial: 264, min: 180, max: 640 };

let nextNotice = 0;
let nextKeyEvent = 0;
let nextReveal = 0;
// Each host.confirm/host.prompt gets its own dialog component (React key), so a question asked
// right after another (production writes confirm twice) does not inherit its busy or typed state.
let nextAsk = 0;

type Dialog =
  | { type: "connection"; conn: Connection | null; folderId: string | null }
  | { type: "import"; preview: ImportPreview }
  | { type: "folder"; folder: Folder }
  | {
      type: "confirm";
      title: string;
      message: string;
      /** Defaults to "Delete". */
      confirmLabel?: string;
      run: () => Promise<void>;
    }
  | { type: "newKey"; conn: Connection; db: string }
  | {
      type: "compare";
      conn: Connection;
      db: string;
      table?: string;
      /** PostgreSQL: the schema to compare. */
      schema?: string;
    }
  | { type: "dump"; conn: Connection; db: string }
  | { type: "restore"; conn: Connection; db: string; pick: RestorePick }
  | { type: "pgRestore"; conn: Connection; db: string; pick: PgRestorePick }
  | {
      type: "sqliteRestore";
      conn: Connection;
      db: string;
      pick: PgRestorePick;
    }
  /** The window is closing with query tabs open: the user's choice about keeping them, null = keep the window open. */
  | {
      type: "keepTabs";
      count: number;
      settle: (choice: KeepChoice | null) => void;
    }
  /** host.confirm: settles exactly once, false on cancel. */
  | {
      type: "ask";
      seq: number;
      opts: ConfirmOptions;
      settle: (ok: boolean) => void;
    }
  | {
      type: "prompt";
      seq: number;
      opts: PromptOptions;
      settle: (values: Record<string, string> | null) => void;
    };

/** Short confirmations ("Copied") leave by themselves; job results stay until dismissed. */
const NOTICE_MS = 4000;
/** The version that ran last, so the first start after an update can say so. */
const LAST_VERSION = "app.lastVersion";

export default function App() {
  const [tree, setTree] = useState<Tree>({ folders: [], connections: [] });
  const [treeError, setTreeError] = useState<AppError | null>(null);
  const [epoch, setEpoch] = useState(0);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [activeObject, setActiveObject] = useState<string | null>(null);
  // The shown tab's database (undefined: the connection's default), for the tree's path.
  const [tabDb, setTabDb] = useState<string | undefined>(undefined);
  // The shown workspace tab: the sidebar brings its row into view when another tab is shown.
  const [shownTab, setShownTab] = useState<string | null>(null);
  // Database picked in the tree per connection; unset falls back to the connection's default.
  const [dbs, setDbs] = useState<Record<string, string | undefined>>({});
  // Redis tree: what the latest command or key tab did to keys; the tree takes it and clears it.
  const [keyEvent, setKeyEvent] = useState<KeyEvent | null>(null);
  // Redis sidebar toggle: expand the key tree to the keys commands and key tabs use.
  const [revealOn, setRevealOn] = useStored<boolean>("redis.reveal", false);
  // Bumped per connection when keys are created, renamed or deleted, so the tree refetches them.
  const [keyEpochs, setKeyEpochs] = useState<Record<string, number>>({});
  const [dialog, setDialogState] = useState<Dialog | null>(null);
  const dialogNow = useRef<Dialog | null>(null);
  // One slot for every dialog: a question it replaces is answered as cancelled, so its caller
  // (an awaiting Apply, the window closing) does not wait forever.
  const setDialog = useCallback(
    (next: Dialog | null | ((cur: Dialog | null) => Dialog | null)) => {
      const cur = dialogNow.current;
      const d = typeof next === "function" ? next(cur) : next;
      if (d === cur) return;
      dialogNow.current = d;
      if (cur?.type === "ask") cur.settle(false);
      else if (cur?.type === "prompt" || cur?.type === "keepTabs") {
        cur.settle(null);
      }
      setDialogState(d);
    },
    [],
  );
  // The sidebar header's "…" menu (import/export), opened under its button.
  const [connMenu, setConnMenu] = useState<{ x: number; y: number } | null>(
    null,
  );
  const t = useT();
  useKeymap();
  // The open Settings section; null = the normal layout.
  const [settings, setSettings] = useState<SectionId | null>(null);
  // The open manual page ("03-query.md#…"); "" = the first page; null = the normal layout.
  const [help, setHelp] = useState<string | null>(null);
  const [aiSettings, setAiSettings] = useState<AiSettings | null>(null);
  const [sidebarWidth, setSidebarWidth] = useStored(
    "layout.sidebar",
    SIDEBAR.initial,
  );
  const [fonts] = useFonts();
  const workspace = useRef<WorkspaceHandle>(null);
  // Bumped per `refreshKey` (a connection, or one of its databases) so the tree refetches that part.
  const [refreshes, setRefreshes] = useState<Record<string, number>>({});
  const [notices, setNotices] = useState<Notice[]>([]);
  // The font settings as the panes take them; the grid canvas cannot follow CSS fallbacks.
  const editorFont = useMemo(() => panelFont(fonts, "editor"), [fonts]);
  const resultsFont = useMemo(() => panelFont(fonts, "results"), [fonts]);
  // "Reveal in sidebar" (tab menu): the tree opens the path and shows it.
  const [reveal, setReveal] = useState<RevealRequest | null>(null);
  const onReveal = (connId: string, path: string[]) => {
    const conn = tree.connections.find((c) => c.id === connId);
    // Redis lists one database at a time, the one picked in the sidebar.
    if (conn?.kind === "redis" && path[0] !== undefined) {
      const name = path[0];
      setDbs((d) => (d[connId] === name ? d : { ...d, [connId]: name }));
    }
    setReveal({ seq: ++nextReveal, connId, path });
  };

  // Closing the window keeps the open tabs for the next start, as far as the setting allows.
  useEffect(() => {
    const unlisten = getCurrentWindow().onCloseRequested(async (event) => {
      // Quitting ends the sessions that tabs keep, which rolls their open transactions back.
      const open = workspace.current?.pending().transactions ?? 0;
      if (open > 0) {
        // The project's TypeScript lib has no `Promise.withResolvers`. A promise settles once,
        // whatever else calls `settle`.
        const go = await new Promise<boolean>((settle) =>
          setDialog({
            type: "ask",
            seq: ++nextAsk,
            opts: {
              title: t("pgsession.endTitle"),
              message:
                open === 1
                  ? t("pgsession.losesOne")
                  : t("pgsession.loses", { n: open }),
              confirmLabel: t("pgsession.quitConfirm"),
            },
            settle,
          }),
        );
        if (!go) {
          event.preventDefault();
          return;
        }
      }
      const saved = workspace.current?.snapshot();
      const mode = restoreMode();
      // Ask only about query tabs: a window with just panels or keys closes without a question.
      if (
        !saved ||
        mode === "never" ||
        (mode === "ask" && !saved.tabs.some((t) => t.kind === "query"))
      ) {
        saveTabs(null);
        return;
      }
      if (mode === "always") {
        saveTabs(saved);
        return;
      }
      const choice = await new Promise<KeepChoice | null>((settle) =>
        setDialog({ type: "keepTabs", count: saved.tabs.length, settle }),
      );
      // Only its own question: a dialog that replaced it stays.
      setDialog((cur) => (cur?.type === "keepTabs" ? null : cur));
      if (choice === null) {
        event.preventDefault();
        return;
      }
      if (choice === "always") setRestoreMode("always");
      if (choice === "never") setRestoreMode("never");
      saveTabs(choice === "always" ? saved : null);
    });
    return () => {
      unlisten.then((off) => off());
    };
  }, [setDialog, t]);

  // Once the connections are known, open the tabs the last session kept.
  const restored = useRef(false);
  useEffect(() => {
    if (restored.current || tree.connections.length === 0) return;
    restored.current = true;
    const saved = restoreMode() === "never" ? null : loadTabs();
    if (saved) workspace.current?.restore(saved);
  }, [tree.connections]);

  const reload = useCallback(() => {
    // The tree is fetched again, and so are the names completion offers.
    invalidateSchema();
    setEpoch((n) => n + 1);
    api.listTree().then(
      (t) => {
        setTree(t);
        setTreeError(null);
      },
      (e) => setTreeError(toAppError(e)),
    );
  }, []);
  useEffect(reload, [reload]);

  const loadAiSettings = useCallback(() => {
    // The panel header just omits the provider if this fails; the dialog shows the error.
    api.getAiSettings().then(setAiSettings, () => setAiSettings(null));
  }, []);
  useEffect(loadAiSettings, [loadAiSettings]);

  useEffect(() => {
    // The webview's own menu (Back, Reload, Print) has no place in the app. Fields keep theirs for copy/paste; Monaco has its own.
    const suppress = (e: MouseEvent) => {
      const target = e.target as Element;
      if (
        !target.closest("input, textarea, [contenteditable], .monaco-editor")
      ) {
        e.preventDefault();
      }
    };
    document.addEventListener("contextmenu", suppress);
    return () => document.removeEventListener("contextmenu", suppress);
  }, []);

  // The manual opens on its shortcut, unless the active connection's engine uses those keys itself.
  const engine = tree.connections.find((c) => c.id === activeId)?.kind;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!pressed(e, "common.help", engine)) return;
      e.preventDefault();
      setHelp((h) => h ?? "");
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [engine]);

  const active = tree.connections.find((c) => c.id === activeId) ?? null;
  const db = active ? (dbs[active.id] ?? homeDb(active)) : null;
  const close = () => setDialog(null);
  // Closes `d` only if it is still the open dialog: settling a confirm can open the next one (a
  // production write asks a second time) before the first one finishes closing.
  const closeIf = (d: Dialog) => setDialog((cur) => (cur === d ? null : cur));
  const closeConnMenu = useCallback(() => setConnMenu(null), []);
  const closeSettings = () => {
    setSettings(null);
    // The panel header shows the provider that was just (maybe) changed.
    loadAiSettings();
  };
  const closeHelp = useCallback(() => setHelp(null), []);
  const keysChanged = (connId: string) =>
    setKeyEpochs((e) => ({ ...e, [connId]: (e[connId] ?? 0) + 1 }));

  // A workspace tab was shown: the tree follows its connection, and its database unless `keepDb` (Redis: only the sidebar changes the sidebar's database).
  // `object` is the table or collection a query tab was opened from, for the tree's highlight.
  const onActivate = useCallback(
    (
      id: string,
      name: string | undefined,
      keepDb: boolean,
      object: string | null,
      tabId: string,
    ) => {
      setActiveId(id);
      setActiveObject(object);
      setTabDb(name);
      setShownTab(tabId);
      if (!keepDb) setDbs((d) => (d[id] === name ? d : { ...d, [id]: name }));
    },
    [],
  );
  const onKeyEventDone = useCallback(
    (seq: number) => setKeyEvent((e) => (e?.seq === seq ? null : e)),
    [],
  );
  /** A Redis command ran, or a key tab was shown, in `touchedDb`: the tree follows when that is its database. */
  const onKeysTouched = (
    connId: string,
    touchedDb: string,
    t: Pick<CommandInfo, "key" | "creates" | "removes" | "refresh">,
  ) => {
    const c = tree.connections.find((x) => x.id === connId);
    if (!c) return;
    if (t.refresh) return keysChanged(connId);
    if (redisDb(c, dbs[connId]) !== touchedDb) return;
    const reveal = revealOn && t.key !== null;
    if (!reveal && !t.creates && t.removes.length === 0) return;
    setKeyEvent({
      seq: ++nextKeyEvent,
      connId,
      db: touchedDb,
      key: t.key,
      creates: t.creates,
      removes: t.removes,
      reveal,
    });
  };

  /** Runs a long job under a notice that shows it is working, then how it ended. `work` returns the success text, or null when the user backed out; `progress` replaces the working text. `cancel` puts a Cancel button on the working notice; it stays until the job ends, since a cancel that lands between two statements can miss and pressing again works. */
  const background = async (
    busy: string,
    failed: string,
    work: (progress: (text: string) => void) => Promise<string | null>,
    cancel?: () => Promise<unknown>,
  ) => {
    const id = nextNotice++;
    const settle = (tone: Notice["tone"], text: string) =>
      setNotices((n) => settleNotice(n, id, tone, text));
    let cancelling = false;
    const action = cancel && {
      label: t("common.cancel"),
      onClick: () => {
        cancelling = true;
        settle("busy", t("shell.cancelling"));
        // Back to the working text, so the user can see the cancel did not take and try again.
        cancel().catch(() => setNotices((n) => cancelFailed(n, id, busy)));
      },
    };
    setNotices((n) => [...n, { id, tone: "busy", text: busy, action }]);
    const drop = () => setNotices((n) => n.filter((x) => x.id !== id));
    try {
      const done = await work((text) => settle("busy", text));
      if (done === null) drop();
      else {
        settle("ok", done);
        // Like notify(): successes leave on their own, errors wait for the user.
        setTimeout(drop, NOTICE_MS);
      }
    } catch (e) {
      const [tone, text] = failedOutcome(
        cancelling,
        toAppError(e).message,
        failed,
      );
      const cancelled = tone === "ok" ? cancelledText(text) : null;
      settle(tone, cancelled ? t(cancelled.key, cancelled.params) : text);
      // A cancel the user asked for is an outcome like a success: it leaves on its own.
      if (tone === "ok") setTimeout(drop, NOTICE_MS);
    }
  };

  // A newer release: one notice when it is found, then the footer item. Downloading and
  // installing each wait for the user.
  const [updateAvailable, setUpdateAvailable] = useState<string | null>(null);
  const [updateDownloading, setUpdateDownloading] = useState(false);
  const [updateReady, setUpdateReady] = useState<string | null>(null);
  // biome-ignore lint/correctness/useExhaustiveDependencies: the handlers only call state setters and downloadUpdate, which reads refs and the host at click time.
  useEffect(() => {
    api.updateStatus().then((s) => {
      setUpdateAvailable(s.available);
      setUpdateReady(s.ready);
      // After an update the new version says so, once.
      const last = localStorage.getItem(LAST_VERSION);
      localStorage.setItem(LAST_VERSION, s.current);
      if (last && last !== s.current) {
        const id = nextNotice++;
        setNotices((n) => [
          ...n,
          {
            id,
            tone: "ok",
            text: t("shell.updated", { version: s.current }),
            action: {
              label: t("shell.updateNotes"),
              onClick: () => api.openLink("releaseNotes"),
            },
          },
        ]);
      }
    });
    const unlisten = api.onUpdate((version) => {
      setUpdateAvailable(version);
      const id = nextNotice++;
      setNotices((n) => [
        ...n,
        {
          id,
          tone: "ok",
          text: t("shell.updateAvailable", { version }),
          action: {
            label: t("shell.updateDownload"),
            onClick: () => {
              setNotices((n) => n.filter((x) => x.id !== id));
              downloadUpdate(version);
            },
          },
        },
      ]);
    });
    return () => {
      unlisten.then((off) => off());
    };
  }, []);

  // Stable per connection list, so memoized panes do not re-render on every App render.
  // biome-ignore lint/correctness/useExhaustiveDependencies: background and keysChanged only call state setters, which are stable.
  const host = useMemo<Host>(() => {
    const notify = (text: string, tone: "ok" | "error" = "ok") => {
      const id = nextNotice++;
      setNotices((n) => [...n, { id, tone, text }]);
      if (tone === "ok") {
        setTimeout(
          () => setNotices((n) => n.filter((x) => x.id !== id)),
          NOTICE_MS,
        );
      }
    };
    return {
      connections: tree.connections,
      putQuery: (connId, text, db) =>
        workspace.current?.putQuery(connId, text, db),
      newQuery: (connId, text, db) =>
        workspace.current?.newQueryWith(connId, text, db),
      runQuery: (connId, text, opts) =>
        workspace.current?.runNew(connId, text, opts?.db, opts?.title),
      openPanel: (spec) => workspace.current?.openPanel(spec),
      openKey: (connId, db, key, type, opts) =>
        workspace.current?.openKey(connId, db, key, type, opts),
      revealKey: (connId, db, key) => {
        setDbs((d) => (d[connId] === db ? d : { ...d, [connId]: db }));
        setKeyEvent({
          seq: ++nextKeyEvent,
          connId,
          db,
          key,
          creates: null,
          removes: [],
          reveal: true,
        });
      },
      newKey: (connId, db) => {
        const conn = tree.connections.find((c) => c.id === connId);
        if (conn) setDialog({ type: "newKey", conn, db });
      },
      confirm: (opts) =>
        new Promise((resolve) => {
          let settled = false;
          setDialog({
            type: "ask",
            seq: ++nextAsk,
            opts,
            settle: (ok) => {
              if (settled) return;
              settled = true;
              resolve(ok);
            },
          });
        }),
      prompt: (opts) =>
        new Promise((resolve) => {
          let settled = false;
          setDialog({
            type: "prompt",
            seq: ++nextAsk,
            opts,
            settle: (values) => {
              if (settled) return;
              settled = true;
              resolve(values);
            },
          });
        }),
      notify,
      background,
      copy: (text, what) =>
        navigator.clipboard.writeText(text).then(
          () =>
            notify(
              what ? t("common.copiedWhat", { what }) : t("common.copied"),
            ),
          (e) => notify(t("common.copyFailed", { error: String(e) }), "error"),
        ),
      refresh: (connId, db) => {
        invalidateSchema(connId, db);
        const key = refreshKey(connId, db);
        setRefreshes((r) => ({ ...r, [key]: (r[key] ?? 0) + 1 }));
      },
      keysChanged,
      compareTable: (connId, db, table) => {
        const conn = tree.connections.find((c) => c.id === connId);
        if (conn) setDialog({ type: "compare", conn, db, table });
      },
    };
  }, [tree.connections]);

  /** Downloads the release a check found; the footer item then offers the restart. */
  const downloadUpdate = (version: string) => {
    setUpdateDownloading(true);
    background(
      t("shell.updateDownloading", { version }),
      t("shell.updateFailed"),
      async () => {
        try {
          const s = await api.updateDownload();
          setUpdateAvailable(s.available);
          setUpdateReady(s.ready);
          return t("shell.updateDownloaded", { version: s.ready ?? version });
        } finally {
          setUpdateDownloading(false);
        }
      },
    );
  };

  /** Restarts into the downloaded release, after asking when that would end work in progress. */
  const installUpdate = async (version: string) => {
    const { running, unapplied, transactions } =
      workspace.current?.pending() ?? {
        running: 0,
        unapplied: 0,
        transactions: 0,
      };
    if (running > 0 || unapplied > 0 || transactions > 0) {
      const lost = [
        running > 0 &&
          (running === 1
            ? t("shell.updateLosesRunsOne")
            : t("shell.updateLosesRuns", { n: running })),
        unapplied > 0 &&
          (unapplied === 1
            ? t("shell.updateLosesEditsOne")
            : t("shell.updateLosesEdits", { n: unapplied })),
        transactions > 0 &&
          (transactions === 1
            ? t("pgsession.losesOne")
            : t("pgsession.loses", { n: transactions })),
      ].filter(Boolean);
      const ok = await host.confirm({
        title: t("shell.updateAskTitle"),
        message: lost.join(" "),
        confirmLabel: t("shell.updateRestart"),
        danger: false,
      });
      if (!ok) return;
    }
    background(
      t("shell.updateInstalling", { version }),
      t("shell.updateFailed"),
      async () => {
        // The restart skips the close handler; keep the tabs unless the user never wants them back.
        saveTabs(
          restoreMode() === "never"
            ? null
            : (workspace.current?.snapshot() ?? null),
        );
        await api.updateInstall();
        return null;
      },
    );
  };

  const selectObject = (conn: Connection, node: ObjectNode) => {
    setActiveId(conn.id);
    const name = databaseOf(node);
    if (name === undefined) return;
    setDbs((d) => ({ ...d, [conn.id]: name }));
    // Redis tabs keep their own database; a tab opened from a table keeps it too (Workspace `setDb`).
    // A PostgreSQL schema also becomes the tab's default schema.
    if (conn.kind !== "redis") {
      workspace.current?.setDb(
        conn.id,
        name,
        node.kind === "schema" ? node.name : undefined,
      );
    }
  };

  /** Picks a connections file and shows what importing it would do. */
  const importConnections = () =>
    background(t("conn.import.busy"), t("conn.import.failed"), async () => {
      const preview = await api.importConnectionsPick();
      if (preview) setDialog({ type: "import", preview });
      return null;
    });

  /** Asks twice for the passphrase that seals the exported passwords; null when the user backs out. */
  const askExportPassphrase = async () => {
    let problem: string | null = null;
    for (;;) {
      const v = await host.prompt({
        title: t("conn.export.title"),
        message: (
          <>
            <p>{t("conn.export.passphraseHelp")}</p>
            {problem && (
              <ErrorBox error={{ kind: "invalid", message: problem }} />
            )}
          </>
        ),
        fields: [
          {
            name: "passphrase",
            label: t("conn.export.passphrase"),
            type: "password",
            required: true,
          },
          {
            name: "confirm",
            label: t("conn.export.confirm"),
            type: "password",
            required: true,
          },
        ],
        submitLabel: t("conn.export.next"),
      });
      if (!v) return null;
      // Counted in characters, like the backend does.
      if ([...v.passphrase].length < 8) problem = t("conn.export.tooShort");
      else if (v.passphrase !== v.confirm) problem = t("conn.export.mismatch");
      else return v.passphrase;
    }
  };

  const exportConnections = async () => {
    const passphrase = await askExportPassphrase();
    if (passphrase === null) return;
    await background(
      t("conn.export.busy"),
      t("conn.export.failed"),
      async () => {
        const r = await api.exportConnections(passphrase);
        return (
          r &&
          t("conn.export.done", {
            connections: r.connections,
            folders: r.folders,
            path: r.path,
          })
        );
      },
    );
  };

  const actions: TreeActions = {
    selectConnection: (conn) => {
      setActiveId(conn.id);
      workspace.current?.focusConnection(conn.id, dbs[conn.id]);
    },
    selectObject,
    openObject: (conn, node, preview) =>
      node.kind === "key"
        ? workspace.current?.openKey(
            conn.id,
            node.path[0],
            node.name,
            node.meta,
            { preview },
          )
        : workspace.current?.openObject(conn, node),
    newKey: (conn, db) => setDialog({ type: "newKey", conn, db }),
    newConnection: (folderId) =>
      setDialog({ type: "connection", conn: null, folderId }),
    editConnection: (conn) =>
      setDialog({ type: "connection", conn, folderId: conn.folderId }),
    deleteConnection: (conn) =>
      setDialog({
        type: "confirm",
        title: t("shell.deleteConnTitle"),
        message: t("shell.deleteConnMessage", { name: conn.name }),
        run: async () => {
          // Stopped first: once the connection is gone the server no longer finds it to cancel.
          await workspace.current?.stopConnection(conn.id);
          await api.deleteConnection(conn.id);
          forgetChat(conn.id);
          setActiveId((id) => (id === conn.id ? null : id));
          reload();
        },
      }),
    duplicateConnection: async (conn) => {
      try {
        const copy = await api.duplicateConnection(
          conn.id,
          t("tree.duplicateName", { name: conn.name }),
        );
        // Opened for editing: a copy is mostly made to change the host or database.
        setDialog({ type: "connection", conn: copy, folderId: copy.folderId });
      } catch (e) {
        host.notify(toAppError(e).message, "error");
      }
      reload();
    },
    connect: async (conn) => {
      if (needsHostKey(conn) && !(await actions.trustHostKey(conn))) return;
      try {
        await api.connectSession(conn.id);
      } catch (e) {
        host.notify(toAppError(e).message, "error");
      }
    },
    // A query still running keeps its own handle and finishes; nothing on the server is lost.
    disconnect: async (conn) => {
      // Closing rolls back the transaction a tab keeps open: ask first.
      if (!((await workspace.current?.confirmDisconnect(conn.id)) ?? true)) {
        return false;
      }
      try {
        await api.closeSession(conn.id);
        workspace.current?.sessionClosed(conn.id);
        return true;
      } catch (e) {
        host.notify(toAppError(e).message, "error");
        return false;
      }
    },
    newFolder: (parentId) =>
      setDialog({ type: "folder", folder: { id: "", name: "", parentId } }),
    editFolder: (folder) => setDialog({ type: "folder", folder }),
    deleteFolder: (folder) =>
      setDialog({
        type: "confirm",
        title: t("shell.deleteFolderTitle"),
        message: t("shell.deleteFolderMessage", { name: folder.name }),
        run: async () => {
          await api.deleteFolder(folder.id);
          reload();
        },
      }),
    move: async (item, parentId, before) => {
      try {
        await (item.kind === "conn"
          ? api.moveConnection(item.id, parentId, before)
          : api.moveFolder(item.id, parentId, before));
        // Only the tree changes; open listings stay as they are.
        setTree(await api.listTree());
      } catch (e) {
        host.notify(toAppError(e).message, "error");
      }
    },
    newQuery: (conn, name) =>
      workspace.current?.newQuery(conn.id, name ?? dbs[conn.id]),
    refresh: (conn, name) => {
      invalidateSchema(conn.id, name);
      const key = refreshKey(conn.id, name);
      setRefreshes((r) => ({ ...r, [key]: (r[key] ?? 0) + 1 }));
    },
    dumpDatabase: (conn, name) => setDialog({ type: "dump", conn, db: name }),
    restoreDatabase: (conn, name) => {
      // Every SQLite connection's database is `main`: its notices name the connection.
      const shown = conn.kind === "sqlite" ? conn.name : name;
      // The busy notice covers the file dialog and the scan of a big file; the options
      // dialog opens with what the scan found.
      background(
        t("shell.restoreReading", { name: shown }),
        t("shell.restoreFailed", { name: shown }),
        async () => {
          if (conn.kind === "sqlite") {
            const pick = await api.sqliteRestorePick();
            if (pick) {
              setDialog({ type: "sqliteRestore", conn, db: name, pick });
            }
            return null;
          }
          if (conn.kind === "postgres") {
            const pick = await api.postgresRestorePick();
            if (pick) setDialog({ type: "pgRestore", conn, db: name, pick });
            return null;
          }
          const pick = await api.mysqlRestorePick(name);
          if (pick) setDialog({ type: "restore", conn, db: name, pick });
          return null;
        },
      );
    },
    compareSchema: (conn, name, schema) =>
      setDialog({ type: "compare", conn, db: name, schema }),
    trustHostKey: async (conn) => {
      const trusted = await trustHostKey(host, conn);
      if (trusted) reload();
      return trusted;
    },
    importConnections: () => importConnections(),
  };

  /** Rethrows a failed dump or restore with the texts the backend wrote itself in the user's language; the server's words stay. */
  const inUserLanguage = (e: unknown): never => {
    const error = toAppError(e);
    throw { ...error, message: dumpErrorText(error.message, t) };
  };

  /** Runs a confirmed restore as a background job; the dialog is already closed. `shown` names the target in the notices, `refreshed` is the database refreshed after it (undefined: the whole connection). */
  const restoreInBackground = (
    conn: Connection,
    shown: string,
    refreshed: string | undefined,
    run: (requestId: string) => Promise<RestoreReport>,
  ) => {
    const requestId = crypto.randomUUID();
    // Not awaited: a notice follows the restore, which can take long.
    background(
      t("shell.restoreBusy", { name: shown }),
      t("shell.restoreFailed", { name: shown }),
      async () => {
        try {
          const r = await run(requestId).catch(inUserLanguage);
          // Imported here, not at the top, to keep the dialogs out of the startup bundle; the
          // restore dialog has loaded it already. The dump summaries below do the same.
          const { restoreSummary } = await import(
            "./components/panels/mysql/MysqlRestoreDialog"
          );
          if (r.failed === 0) return restoreSummary(r);
          // Failures stay on screen until dismissed, like an error.
          host.notify(restoreSummary(r), "error");
          return null;
        } finally {
          // Statements before a failure or a cancel have already changed the database, and a new one exists.
          actions.refresh(conn, refreshed);
        }
      },
      () => api.cancelQuery(conn.id, requestId),
    );
  };

  return (
    <div className={IS_MAC ? "app mac" : "app"} style={fontVars(fonts)}>
      {/* Hidden, not unmounted, while Settings or Help is open: editor text, results, chats and the tree survive. */}
      <div className="shell" hidden={settings !== null || help !== null}>
        <aside className="sidebar" style={{ width: sidebarWidth }}>
          <header className="sidebar-header" data-tauri-drag-region="deep">
            <img className="app-mark" src={appIcon} alt="DBique" />
            <span className="sidebar-title">{t("shell.connections")}</span>
            <IconButton
              icon="plus"
              label={t("shell.newConnection")}
              onClick={() => actions.newConnection(null)}
            />
            <IconButton
              icon="folderPlus"
              label={t("shell.newFolder")}
              onClick={() => actions.newFolder(null)}
            />
            <button
              type="button"
              className="icon-btn"
              aria-label={t("conn.menu.title")}
              title={t("conn.menu.title")}
              onClick={(e) => {
                const box = e.currentTarget.getBoundingClientRect();
                setConnMenu({ x: box.left, y: box.bottom });
              }}
            >
              <Icon name="more" />
            </button>
            <IconButton
              icon="refresh"
              label={t("common.refresh")}
              onClick={reload}
            />
          </header>
          <ConnectionTree
            tree={tree}
            error={treeError}
            epoch={epoch}
            activeId={activeId}
            activeObject={activeObject}
            shownTab={shownTab}
            activeDb={
              active?.kind === "redis"
                ? db
                : (tabDb ?? (active && homeDb(active)))
            }
            dbs={dbs}
            keyEvent={keyEvent}
            reveal={reveal}
            onKeyEventDone={onKeyEventDone}
            revealOn={revealOn}
            onRevealOn={setRevealOn}
            keyEpochs={keyEpochs}
            refreshes={refreshes}
            actions={actions}
            host={host}
          />
          <footer className="sidebar-footer">
            <IconButton
              icon="gear"
              label={t("shell.settings")}
              onClick={() => setSettings("appearance")}
            />
            <IconButton
              icon="help"
              label={tip(t("keymap.tipHelp"), "common.help")}
              onClick={() => setHelp("")}
            />
            {updateReady ? (
              <button
                type="button"
                className="icon-btn update-item ready"
                aria-label={t("shell.updateRestartTitle", {
                  version: updateReady,
                })}
                title={t("shell.updateRestartTitle", { version: updateReady })}
                onClick={() => installUpdate(updateReady)}
              >
                <Icon name="refresh" />
              </button>
            ) : (
              updateAvailable && (
                <button
                  type="button"
                  className="icon-btn update-item"
                  disabled={updateDownloading}
                  aria-label={t(
                    updateDownloading
                      ? "shell.updateDownloading"
                      : "shell.updateDownloadTitle",
                    { version: updateAvailable },
                  )}
                  title={t(
                    updateDownloading
                      ? "shell.updateDownloading"
                      : "shell.updateDownloadTitle",
                    { version: updateAvailable },
                  )}
                  onClick={() => downloadUpdate(updateAvailable)}
                >
                  {updateDownloading ? (
                    <span className="notice-spin" aria-hidden="true" />
                  ) : (
                    <Icon name="update" />
                  )}
                </button>
              )
            )}
          </footer>
        </aside>
        <Splitter
          label={t("shell.resizeSidebar")}
          orientation="vertical"
          pane="before"
          size={sidebarWidth}
          onResize={setSidebarWidth}
          {...SIDEBAR}
        />

        <Workspace
          ref={workspace}
          conn={active}
          db={db}
          connections={tree.connections}
          editorFont={editorFont}
          resultsFont={resultsFont}
          aiSettings={aiSettings}
          onOpenSettings={() => setSettings("ai")}
          onActivate={onActivate}
          onKeysChanged={keysChanged}
          onKeysTouched={onKeysTouched}
          onReveal={onReveal}
          host={host}
        />
      </div>
      {settings && (
        <SettingsScreen
          section={settings}
          onSection={setSettings}
          onClose={closeSettings}
          sidebarWidth={sidebarWidth}
          update={{
            available: updateAvailable,
            downloading: updateDownloading,
            ready: updateReady,
            onDownload: downloadUpdate,
            onInstall: installUpdate,
          }}
        />
      )}
      {help !== null && !settings && (
        <HelpScreen
          page={help}
          onPage={setHelp}
          onClose={closeHelp}
          sidebarWidth={sidebarWidth}
        />
      )}

      {dialog?.type === "connection" && (
        <ConnectionDialog
          conn={dialog.conn}
          folderId={dialog.folderId}
          folders={tree.folders}
          onClose={close}
          openTransactions={() =>
            dialog.conn
              ? (workspace.current?.openTransactions(dialog.conn.id) ?? 0)
              : 0
          }
          onSaved={(saved) => {
            // Saving closed the connection's session, with what its tabs kept.
            workspace.current?.sessionClosed(saved.id);
            close();
            forgetChat(saved.id);
            setActiveId(saved.id);
            // The default database may have changed.
            setDbs((d) => ({ ...d, [saved.id]: undefined }));
            reload();
          }}
        />
      )}
      {dialog?.type === "import" && (
        <ConnectionImportDialog
          preview={dialog.preview}
          onClose={close}
          onImport={async (passphrase) => {
            const r = await api.importConnections(
              dialog.preview.bundle,
              passphrase,
            );
            close();
            reload();
            const done = t(
              r.secretsRestored > 0
                ? "conn.import.doneSecrets"
                : "conn.import.done",
              {
                added: r.added,
                skipped: r.skipped,
                folders: r.foldersAdded,
                secrets: r.secretsRestored,
              },
            );
            // A refused password means the file was changed on the way: that stays until dismissed.
            if (r.secretsRejected > 0) {
              host.notify(
                `${done} ${t("conn.import.rejected", { rejected: r.secretsRejected })}`,
                "error",
              );
            } else host.notify(done);
          }}
        />
      )}
      {dialog?.type === "folder" && (
        <FolderDialog
          folder={dialog.folder}
          folders={tree.folders}
          onClose={close}
          onSaved={() => {
            close();
            reload();
          }}
        />
      )}
      {dialog?.type === "confirm" && (
        <ConfirmDialog
          title={dialog.title}
          message={dialog.message}
          confirmLabel={dialog.confirmLabel ?? t("common.delete")}
          onConfirm={dialog.run}
          onClose={close}
        />
      )}
      {dialog?.type === "keepTabs" && (
        <KeepTabsDialog
          count={dialog.count}
          onChoose={dialog.settle}
          onCancel={() => dialog.settle(null)}
        />
      )}
      {dialog?.type === "ask" && (
        <ConfirmDialog
          key={dialog.seq}
          title={dialog.opts.title}
          message={dialog.opts.message}
          confirmLabel={dialog.opts.confirmLabel ?? t("common.ok")}
          typed={dialog.opts.typed}
          danger={dialog.opts.danger ?? true}
          onConfirm={async () => dialog.settle(true)}
          onClose={() => {
            dialog.settle(false);
            closeIf(dialog);
          }}
        />
      )}
      {dialog?.type === "prompt" && (
        <PromptDialog
          key={dialog.seq}
          title={dialog.opts.title}
          message={dialog.opts.message}
          fields={dialog.opts.fields}
          submitLabel={dialog.opts.submitLabel}
          validate={dialog.opts.validate}
          onSubmit={(values) => {
            dialog.settle(values);
            closeIf(dialog);
          }}
          onClose={() => {
            dialog.settle(null);
            closeIf(dialog);
          }}
        />
      )}
      {dialog?.type === "newKey" && (
        <NewKeyDialog
          conn={dialog.conn}
          db={dialog.db}
          onClose={close}
          onCreated={(key, type) => {
            const { conn, db } = dialog;
            close();
            keysChanged(conn.id);
            setActiveId(conn.id);
            setDbs((d) => ({ ...d, [conn.id]: db }));
            workspace.current?.openKey(conn.id, db, key, type);
          }}
        />
      )}
      {dialog?.type === "compare" && dialog.conn.kind === "postgres" && (
        <PgSchemaCompareDialog
          source={{
            conn: dialog.conn,
            db: dialog.db,
            schema: dialog.schema,
          }}
          connections={tree.connections.filter((c) => c.kind === "postgres")}
          onClose={close}
          onCompare={(other) => {
            const { conn, db: name, schema = "" } = dialog;
            close();
            host.openPanel({
              connId: conn.id,
              db: name,
              panel: "postgres.compare",
              title: {
                key: "pgsync.tabTitle",
                params: {
                  a: `${name}.${schema}`,
                  b: `${other.db}.${other.schema}`,
                },
              },
              key: [name, schema, other.conn.id, other.db, other.schema].join(
                "\0",
              ),
              props: {
                schema,
                other: {
                  connId: other.conn.id,
                  db: other.db,
                  schema: other.schema,
                },
              },
            });
          }}
        />
      )}
      {dialog?.type === "compare" && dialog.conn.kind !== "postgres" && (
        <SchemaCompareDialog
          source={{ conn: dialog.conn, db: dialog.db, table: dialog.table }}
          connections={tree.connections.filter(
            (c) => engineOf(c.kind) === engineOf(dialog.conn.kind),
          )}
          onClose={close}
          onCompare={(other) => {
            const { conn, db: name, table } = dialog;
            close();
            workspace.current?.openDiff(
              { connId: conn.id, db: name, table },
              { connId: other.conn.id, db: other.db, table: other.table },
            );
          }}
        />
      )}
      {dialog?.type === "dump" && dialog.conn.kind === "postgres" && (
        <PgDumpDialog
          conn={dialog.conn}
          db={dialog.db}
          onClose={close}
          onDump={(options) => {
            const { conn, db: name } = dialog;
            const requestId = crypto.randomUUID();
            close();
            background(
              t("shell.dumpBusy", { name }),
              t("shell.dumpFailed", { name }),
              async () => {
                const r = await api
                  .postgresDump(conn.id, requestId, name, options)
                  .catch(inUserLanguage);
                const { pgDumpSummary } = await import(
                  "./components/panels/postgres/PgDumpDialog"
                );
                return r && pgDumpSummary(name, r);
              },
              () => api.cancelQuery(conn.id, requestId),
            );
          }}
        />
      )}
      {dialog?.type === "pgRestore" && (
        <PgRestoreDialog
          conn={dialog.conn}
          db={dialog.db}
          pick={dialog.pick}
          onClose={close}
          onRestore={(options) => {
            const { conn, db: name, pick } = dialog;
            const { newDatabase } = options;
            close();
            restoreInBackground(
              conn,
              newDatabase ?? name,
              newDatabase ? undefined : name,
              (requestId) =>
                api.postgresRestoreRun(
                  conn.id,
                  requestId,
                  name,
                  pick.token,
                  options,
                ),
            );
          }}
        />
      )}
      {dialog?.type === "dump" && dialog.conn.kind === "sqlite" && (
        <SqliteDumpDialog
          conn={dialog.conn}
          onClose={close}
          onDump={(options) => {
            const { conn } = dialog;
            const requestId = crypto.randomUUID();
            close();
            background(
              t("shell.dumpBusy", { name: conn.name }),
              t("shell.dumpFailed", { name: conn.name }),
              async () => {
                const r = await api
                  .sqliteDump(conn.id, requestId, options)
                  .catch(inUserLanguage);
                const { dumpSummary } = await import(
                  "./components/panels/mysql/MysqlDumpDialog"
                );
                return r && dumpSummary(conn.name, r);
              },
              () => api.cancelQuery(conn.id, requestId),
            );
          }}
        />
      )}
      {dialog?.type === "sqliteRestore" && (
        <SqliteRestoreDialog
          conn={dialog.conn}
          pick={dialog.pick}
          onClose={close}
          onRestore={() => {
            const { conn, db: name, pick } = dialog;
            close();
            restoreInBackground(conn, conn.name, name, async (requestId) => ({
              ...(await api.sqliteRestoreRun(conn.id, requestId, pick.token)),
              database: conn.name,
            }));
          }}
        />
      )}
      {dialog?.type === "dump" && engineOf(dialog.conn.kind) === "mysql" && (
        <MysqlDumpDialog
          conn={dialog.conn}
          db={dialog.db}
          onClose={close}
          onDump={(options) => {
            const { conn, db: name } = dialog;
            const requestId = crypto.randomUUID();
            close();
            background(
              t("shell.dumpBusy", { name }),
              t("shell.dumpFailed", { name }),
              async () => {
                const r = await api.mysqlDump(
                  conn.id,
                  requestId,
                  name,
                  options,
                );
                const { dumpSummary } = await import(
                  "./components/panels/mysql/MysqlDumpDialog"
                );
                return r && dumpSummary(name, r);
              },
              () => api.cancelQuery(conn.id, requestId),
            );
          }}
        />
      )}
      {dialog?.type === "restore" && (
        <MysqlRestoreDialog
          conn={dialog.conn}
          db={dialog.db}
          pick={dialog.pick}
          onClose={close}
          onRestore={(options) => {
            const { conn, db: name, pick } = dialog;
            const { newDatabase } = options;
            close();
            restoreInBackground(
              conn,
              newDatabase ?? name,
              newDatabase ? undefined : name,
              (requestId) =>
                api.mysqlRestoreRun(
                  conn.id,
                  requestId,
                  name,
                  pick.token,
                  options,
                ),
            );
          }}
        />
      )}

      {connMenu && (
        <ContextMenu
          {...connMenu}
          items={[
            { label: t("conn.menu.export"), onSelect: exportConnections },
            { label: t("conn.menu.import"), onSelect: importConnections },
          ]}
          onClose={closeConnMenu}
        />
      )}

      <Notices
        notices={notices}
        onDismiss={(id) => setNotices((n) => n.filter((x) => x.id !== id))}
        // Running work stays: its notice turns into the outcome when it ends.
        onClear={() => setNotices((n) => n.filter((x) => x.tone === "busy"))}
        docked={settings === null && help === null}
      />

      {/* Glide Data Grid renders its cell overlay into #portal. */}
      <div id="portal" />
    </div>
  );
}
