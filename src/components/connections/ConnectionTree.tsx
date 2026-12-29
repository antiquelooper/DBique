import {
  type MouseEvent,
  memo,
  type PointerEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { flushSync } from "react-dom";
import { api } from "../../lib/api";
import type { Host } from "../../lib/host";
import { locale, type TextKey, t, useT } from "../../lib/i18n";
import { pressed, tip } from "../../lib/keymap";
import { needsHostKey } from "../../lib/ssh";
import {
  filterTree,
  listKey,
  matcher,
  type TreeFilter,
} from "../../lib/treeFilter";
import { closeOtherDbs } from "../../lib/treeOpen";
import {
  type Hit,
  type Place,
  placeFor,
  type TreeMove,
} from "../../lib/treeOrder";
import { sameRow } from "../../lib/treeRow";
import { type RowRange, renderedRows, visibleRows } from "../../lib/treeWindow";
import type {
  AppError,
  Connection,
  Folder,
  KeyList,
  ObjectNode,
  SessionStatus,
  Tree,
} from "../../lib/types";
import { connAddress, engineOf, redisDb, toAppError } from "../../lib/util";
import { ContextMenu, type MenuEntry } from "../ContextMenu";
import { EngineIcon, Icon, IconButton, KeyType } from "../Icon";
import { ErrorBox } from "../Modal";
import { ENGINE_MENUS, joinGroups } from "../menus";
import { ConnBadges } from "./ConnBadges";

/** The `refreshes` key of a connection, or of one of its databases. */
export const refreshKey = (connId: string, db?: string) =>
  db === undefined ? connId : `${connId}\0${db}`;

/** Key of an object list: changes when the whole tree or this connection/database is refreshed. */
const bumps = (ctx: Ctx, connId: string, db?: string) =>
  `${ctx.epoch}:${ctx.reconnects[connId] ?? 0}:${ctx.refreshes[refreshKey(connId, db)] ?? 0}`;

function objectMenu(
  conn: Connection,
  node: ObjectNode,
  on: TreeActions,
  host: Host,
): MenuEntry[] {
  const engine = ENGINE_MENUS[conn.kind];
  if (node.leaf) {
    return joinGroups(
      [
        {
          label: t("tree.openInTab"),
          onSelect: () => on.openObject(conn, node),
        },
        {
          label: t("tree.copyName"),
          onSelect: () => navigator.clipboard.writeText(node.name),
        },
      ],
      engine.object?.(conn, node, host) ?? [],
    );
  }
  const db = node.path[0];
  // A PostgreSQL schema is only a level between a database and its tables, not where a tab runs.
  if (node.kind === "schema") {
    return joinGroups(
      engine.schema?.(conn, db, node.name, host) ?? [],
      // PostgreSQL schema sync
      conn.kind === "postgres"
        ? [
            {
              label: t("pgsync.compare"),
              onSelect: () => on.compareSchema(conn, db, node.name),
            },
          ]
        : [],
      [{ label: t("common.refresh"), onSelect: () => on.refresh(conn, db) }],
    );
  }
  return joinGroups(
    [{ label: t("tabs.new"), onSelect: () => on.newQuery(conn, db) }],
    // A SQLite dump and restore are of `main`: a restore file's names are unqualified.
    engineOf(conn.kind) === "mysql" ||
      conn.kind === "postgres" ||
      (conn.kind === "sqlite" && db === "main")
      ? [
          { label: t("tree.dump"), onSelect: () => on.dumpDatabase(conn, db) },
          {
            label: t("tree.restore"),
            disabled: conn.readOnly,
            onSelect: () => on.restoreDatabase(conn, db),
          },
          ...(engineOf(conn.kind) === "mysql"
            ? [
                {
                  label: t("tree.compare"),
                  onSelect: () => on.compareSchema(conn, db),
                },
              ]
            : []),
        ]
      : [],
    // `main` or an attached database, with another connection's or one attached beside it.
    conn.kind === "sqlite"
      ? [
          {
            label: t("sqlitedb.compare"),
            onSelect: () => on.compareSchema(conn, db),
          },
        ]
      : [],
    engine.database?.(conn, db, host) ?? [],
    [{ label: t("common.refresh"), onSelect: () => on.refresh(conn, db) }],
  );
}

export interface TreeActions {
  selectConnection: (conn: Connection) => void;
  selectObject: (conn: Connection, node: ObjectNode) => void;
  /** `preview`: a Redis key opens in the connection's preview tab (a click) instead of a tab of its own (double-click). */
  openObject: (conn: Connection, node: ObjectNode, preview?: boolean) => void;
  newKey: (conn: Connection, db: string) => void;
  newConnection: (folderId: string | null) => void;
  editConnection: (conn: Connection) => void;
  deleteConnection: (conn: Connection) => void;
  /** Opens the session now; an SSH connection asks to trust its host key first. */
  connect: (conn: Connection) => void;
  /** Closes the session (and its Redis streams); the next use connects again. False: it was not closed (the user kept it, or closing failed). */
  disconnect: (conn: Connection) => Promise<boolean>;
  /** Saves a copy with the same settings and secrets, then opens it for editing. */
  duplicateConnection: (conn: Connection) => void;
  newFolder: (parentId: string | null) => void;
  editFolder: (folder: Folder) => void;
  deleteFolder: (folder: Folder) => void;
  /** Moves a folder or connection into `parentId` (null: the root), before `before` (null: last). */
  move: (
    item: TreeMove,
    parentId: string | null,
    before: string | null,
  ) => void;
  /** Opens a new query tab on a connection, in `db` when given. */
  newQuery: (conn: Connection, db?: string) => void;
  /** Refetches a connection's listing, or one database's. */
  refresh: (conn: Connection, db?: string) => void;
  /** MySQL, PostgreSQL and SQLite database tools. */
  dumpDatabase: (conn: Connection, db: string) => void;
  restoreDatabase: (conn: Connection, db: string) => void;
  /** `schema`: a PostgreSQL schema of `db`; MySQL and SQLite compare the database. */
  compareSchema: (conn: Connection, db: string, schema?: string) => void;
  /** The first connection through an SSH tunnel: shows the server's host key and stores it when trusted. True = trusted. */
  trustHostKey: (conn: Connection) => Promise<boolean>;
  /** Connections file: the import preview opens when a file is picked. */
  importConnections: () => void;
}

/** What a Redis command or key tab did to keys; App sends it, the sidebar's RedisBrowser takes it. */
export interface KeyEvent {
  seq: number;
  connId: string;
  db: string;
  /** The first key the command named, or the key tab shown. */
  key: string | null;
  /** TYPE of `key` when the command created it. */
  creates: string | null;
  /** Keys the command deleted. */
  removes: string[];
  /** Expand to `key`, select it and scroll it into view. */
  reveal: boolean;
}

/** "Reveal in sidebar" from a tab: open the way to `path` ([] = the connection, [db], [db, table], PostgreSQL [db, schema, table]) and show it. */
export interface RevealRequest {
  seq: number;
  connId: string;
  path: string[];
}

interface KeyRef {
  connId: string;
  db: string;
  key: string;
}

interface Drag {
  item: TreeMove;
  /** Where it would go; undefined: nowhere. */
  over: Place | undefined;
}

/** How long a press holds before it picks a row up. */
const HOLD_MS = 200;

/** The folder or connection row under the pointer, else the folder the pointer is in. */
function hitAt(x: number, y: number): Hit | undefined {
  const el = document.elementFromPoint(x, y);
  const row = el?.closest<HTMLElement>(".row");
  const li = row?.parentElement;
  const kind = li?.dataset.move;
  if (row && li && (kind === "folder" || kind === "conn")) {
    const r = row.getBoundingClientRect();
    return { kind, id: li.dataset.id ?? "", frac: (y - r.top) / r.height };
  }
  const area = el?.closest<HTMLElement>("[data-drop]");
  return area ? { parentId: area.dataset.drop || null } : undefined;
}

/** `a:b:c` -> ["a:", "a:b:"]: the folders above a key. */
function folderPrefixes(key: string): string[] {
  const out: string[] = [];
  let prefix = "";
  for (const part of key.split(":").slice(0, -1)) {
    prefix += `${part}:`;
    out.push(prefix);
  }
  return out;
}

interface Ctx {
  tree: Tree;
  /** Object lists are keyed by this, so bumping it refetches every open listing. */
  epoch: number;
  activeId: string | null;
  /** The table or collection the shown query tab came from (`connId\0db\0name`), or null. */
  activeObject: string | null;
  /** Folders holding the active connection: the top of the highlighted path. */
  pathFolders: ReadonlySet<string>;
  /** The shown tab's database on the highlighted path: the one its table or key came from, else the tab's current one. */
  pathDb: string | null;
  /** The database picked in the sidebar per connection (Redis shows its own pick, whichever tab is shown). */
  dbs: Record<string, string | undefined>;
  /** Redis: reveal the keys that commands and key tabs use. */
  revealOn: boolean;
  setRevealOn: (on: boolean) => void;
  /** The latest key event no RedisBrowser has taken yet. */
  keyEvent: KeyEvent | null;
  keyEventDone: (seq: number) => void;
  /** The latest reveal: its row is selected and scrolled into view. */
  revealed: RevealRequest | null;
  selectedKey: KeyRef | null;
  selectKey: (key: KeyRef) => void;
  /** A key to scroll into view; `seq` scrolls again to the same key. */
  scrollTo: (KeyRef & { seq: number }) | null;
  scrollToKey: (key: KeyRef) => void;
  /** The scroll happened; ask for no more. */
  scrollDone: () => void;
  /** Per connection; bumping one refetches that connection's Redis keys and key counts. */
  keyEpochs: Record<string, number>;
  /** Bumped by `actions.refresh` per `refreshKey`; refetches that connection or database. */
  refreshes: Record<string, number>;
  actions: TreeActions;
  /** Engine menus act through it. */
  host: Host;
  /** Nodes flipped from their default: folders start open, everything else closed. */
  toggled: ReadonlySet<string>;
  toggle: (key: string) => void;
  /** Opens the context menu at the cursor; suppresses the webview's own. */
  showMenu: (e: MouseEvent, items: MenuEntry[]) => void;
  drag: Drag | null;
  /** A pointer went down on a folder or connection row: a long press picks it up. */
  press: (e: PointerEvent, item: TreeMove) => void;
  /** Session state per connection id: open (green) or failed (red). */
  links: ReadonlyMap<string, Link>;
  /** Per connection; bumped when it turns green again after red, so listings that failed meanwhile refetch. */
  reconnects: Record<string, number>;
  /** The name filter, while it has text; null also below a row the user opened while filtering. */
  filter: Filtering | null;
  /** Every object list loaded so far, by `listKey`: what the filter searches. */
  lists: ReadonlyMap<string, ObjectNode[]>;
  listed: (connId: string, path: string[], items: ObjectNode[]) => void;
}

interface Filtering extends TreeFilter {
  /** Rows opened or closed while filtering; the others are open when they are above a match. */
  open: ReadonlyMap<string, boolean>;
  toggle: (key: string) => void;
}

/** Folders and SQLite's only database start open, everything else closed; while filtering, the rows above a match are open. */
function isOpen(ctx: Ctx, key: string, openByDefault = false) {
  const f = ctx.filter;
  return f
    ? (f.open.get(key) ?? f.through.has(key))
    : openByDefault !== ctx.toggled.has(key);
}

/**
 * `open` plus what leads to a row: the folders above the connection, the connection, and the rows
 * above the last name of `path` (opening a database closes the connection's other databases).
 */
function openTo(
  open: ReadonlySet<string>,
  { folders, connections }: Tree,
  connId: string,
  path: string[],
): Set<string> {
  const next = new Set(open);
  const conn = connections.find((c) => c.id === connId);
  for (
    let id = conn?.folderId;
    id;
    id = folders.find((f) => f.id === id)?.parentId
  ) {
    // Folders are open unless toggled.
    next.delete(`f:${id}`);
  }
  next.add(`c:${connId}`);
  for (let n = 1; n < path.length; n++) {
    const key = `o:${connId}\0${path.slice(0, n).join("\0")}`;
    // SQLite's database is open unless toggled, like a folder.
    if (conn?.kind === "sqlite") {
      next.delete(key);
    } else {
      next.add(key);
      closeOtherDbs(next, key);
    }
  }
  return next;
}

/** Opens or closes a row; while filtering, only until the filter is cleared. */
const flip = (ctx: Ctx, key: string) => (ctx.filter ?? ctx).toggle(key);

/** What a row's children see: below a row the user opened while filtering (not above a match), everything. */
const inside = (ctx: Ctx, key: string): Ctx =>
  ctx.filter && !ctx.filter.through.has(key) ? { ...ctx, filter: null } : ctx;

/** The filter's regex when `name` has a hit: a row without one stays as it is while the filter is typed. */
const hits = (ctx: Ctx, name: string) =>
  ctx.filter && name.search(ctx.filter.re) >= 0 ? ctx.filter.re : undefined;

type Link = "connected" | "failed";

const LINK_LABEL: Record<Link, TextKey> = {
  connected: "tree.connected",
  failed: "tree.connectFailed",
};

// Stable identity: ObjectList refetches whenever its `path` prop changes.
const ROOT: string[] = [];

// Seqs of the sidebar following the shown tab; negative so they never equal a "Reveal in sidebar" seq.
let follows = 0;

export function ConnectionTree({
  tree,
  error,
  epoch,
  activeId,
  activeObject,
  shownTab,
  activeDb,
  dbs,
  keyEvent,
  reveal,
  onKeyEventDone,
  revealOn,
  onRevealOn,
  keyEpochs,
  refreshes,
  actions,
  host,
}: {
  tree: Tree;
  error: AppError | null;
  epoch: number;
  activeId: string | null;
  activeObject: string | null;
  /** The shown workspace tab's id: another one brings its row into view. */
  shownTab: string | null;
  activeDb: string | null;
  dbs: Record<string, string | undefined>;
  keyEvent: KeyEvent | null;
  reveal: RevealRequest | null;
  onKeyEventDone: (seq: number) => void;
  revealOn: boolean;
  onRevealOn: (on: boolean) => void;
  keyEpochs: Record<string, number>;
  refreshes: Record<string, number>;
  actions: TreeActions;
  host: Host;
}) {
  const t = useT();
  const [toggled, setToggled] = useState<ReadonlySet<string>>(() => new Set());
  // Connection states from the backend: green connected, red failed.
  const [links, setLinks] = useState<ReadonlyMap<string, Link>>(
    () => new Map(),
  );
  const [reconnects, setReconnects] = useState<Record<string, number>>({});
  const shown = useRef<ReadonlyMap<string, Link>>(new Map());
  useEffect(() => {
    let live = true;
    let heard = false;
    const show = (s: SessionStatus) => {
      const next = new Map([
        ...s.failed.map((id): [string, Link] => [id, "failed"]),
        ...s.connected.map((id): [string, Link] => [id, "connected"]),
      ]);
      // Back from red: its listings still hold the error from while it was down.
      const back = s.connected.filter(
        (id) => shown.current.get(id) === "failed",
      );
      shown.current = next;
      setLinks(next);
      if (back.length > 0)
        setReconnects((r) => {
          const out = { ...r };
          for (const id of back) out[id] = (out[id] ?? 0) + 1;
          return out;
        });
    };
    const unlisten = api.onSessions((s) => {
      heard = true;
      if (live) show(s);
    });
    // Listening first, then reading: an event that beats the read is newer, so it wins.
    api.openSessions().then(
      (s) => live && !heard && show(s),
      // Without the list the rows just show no mark until the next change.
      () => {},
    );
    return () => {
      live = false;
      unlisten.then((stop) => stop());
    };
  }, []);
  const toggle = (key: string) =>
    setToggled((s) => {
      const next = new Set(s);
      if (next.has(key)) next.delete(key);
      else {
        next.add(key);
        closeOtherDbs(next, key);
      }
      return next;
    });
  // The shown tab's row: its table or key, else its database, else its connection. A tab moved to
  // another database since it was opened from a table shows that database instead.
  const shownPath = () => {
    const object = activeObject?.startsWith(`${activeId}\0`)
      ? activeObject.split("\0").slice(1)
      : null;
    return object && (!activeDb || object[0] === activeDb)
      ? object
      : activeDb
        ? [activeDb]
        : [];
  };
  const collapseAll = () => {
    search("");
    // Folders are open unless toggled; everything else is closed unless toggled.
    setToggled(new Set(tree.folders.map((f) => `f:${f.id}`)));
  };
  // The name filter keeps its own open/closed rows, so clearing it brings back the tree as it was.
  const [query, setQuery] = useState("");
  const [overrides, setOverrides] = useState<ReadonlyMap<string, boolean>>(
    () => new Map(),
  );
  const [lists, setLists] = useState<ReadonlyMap<string, ObjectNode[]>>(
    () => new Map(),
  );
  const listed = useCallback(
    (connId: string, path: string[], items: ObjectNode[]) =>
      setLists((m) => new Map(m).set(listKey(connId, path), items)),
    [],
  );
  // One regex per query: rows compare it to tell whether their marked hits changed.
  const re = useMemo(() => matcher(query), [query]);
  const found = useMemo(
    () => re && filterTree(tree, lists, re),
    [tree, lists, re],
  );
  // Rows that did not re-render keep an older `ctx`: what they call must act on the latest state.
  const foundNow = useRef(found);
  useEffect(() => {
    foundNow.current = found;
  });
  const actionsNow = useRef(actions);
  useEffect(() => {
    actionsNow.current = actions;
  });
  // App passes new actions every render; rows call the latest through this one object.
  const on = useMemo(
    () =>
      new Proxy({} as TreeActions, {
        get: (_, name) => actionsNow.current[name as keyof TreeActions],
      }),
    [],
  );
  const search = (text: string) => {
    setQuery(text);
    if (!text.trim()) setOverrides(new Map());
  };
  const input = useRef<HTMLInputElement>(null);
  const nav = useRef<HTMLElement>(null);
  const engine = tree.connections.find((c) => c.id === activeId)?.kind;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const el = input.current;
      // Not while Settings or Help cover the sidebar, or a dialog is open.
      if (
        !el ||
        el.closest("[hidden]") ||
        document.querySelector("dialog[open]") ||
        !pressed(e, "common.focusTree", engine)
      ) {
        return;
      }
      e.preventDefault();
      el.focus();
      el.select();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [engine]);
  const [selectedKey, selectKey] = useState<KeyRef | null>(null);
  // A key a command revealed stays marked only while the same tab is shown; another tab has its
  // own path.
  // biome-ignore lint/correctness/useExhaustiveDependencies: clears whenever the shown tab's object changes.
  useEffect(() => selectKey(null), [activeObject]);
  const [scrollTo, setScrollTo] = useState<(KeyRef & { seq: number }) | null>(
    null,
  );
  const scrolls = useRef(0);
  const scrollToKey = useCallback((key: KeyRef) => {
    setScrollTo({ ...key, seq: ++scrolls.current });
  }, []);
  const scrollDone = useCallback(() => setScrollTo(null), []);
  const toggledNow = useRef(toggled);
  useEffect(() => {
    toggledNow.current = toggled;
  });
  // A reveal opens the connection and the folders above the key, and selects it; the connection's RedisBrowser scrolls to it once its keys are loaded.
  useEffect(() => {
    if (!keyEvent) return;
    const { connId, db, key, reveal, seq } = keyEvent;
    if (!reveal || key === null) {
      // A collapsed connection lists no keys, so there is nothing to patch.
      if (!toggledNow.current.has(`c:${connId}`)) onKeyEventDone(seq);
      return;
    }
    setToggled(
      (s) =>
        new Set([
          ...s,
          `c:${connId}`,
          ...folderPrefixes(key).map((p) => `k:${connId}\0${db}\0${p}`),
        ]),
    );
    selectKey({ connId, db, key });
  }, [keyEvent, onKeyEventDone]);
  const treeNow = useRef(tree);
  useEffect(() => {
    treeNow.current = tree;
  });
  const [revealed, setRevealed] = useState<RevealRequest | null>(null);
  useEffect(() => {
    if (!reveal) return;
    // A filter could hide the row being revealed.
    setQuery("");
    setOverrides(new Map());
    setToggled((s) => openTo(s, treeNow.current, reveal.connId, reveal.path));
    setRevealed(reveal);
  }, [reveal]);
  // The sidebar follows the shown tab: when another tab is shown, the rows above its row open and
  // the row scrolls into view once its list has loaded. Changes to the same tab (picking another
  // database in the tree) leave the rows as the user set them.
  const known = tree.connections.some((c) => c.id === activeId);
  // biome-ignore lint/correctness/useExhaustiveDependencies: only another shown tab, or its connection appearing in the tree, moves the sidebar.
  useEffect(() => {
    if (!activeId || !known || query.trim()) return;
    const path = shownPath();
    setToggled((s) => openTo(s, tree, activeId, path));
    setRevealed({ seq: --follows, connId: activeId, path });
  }, [shownTab, known]);
  const [menu, setMenu] = useState<{
    x: number;
    y: number;
    items: MenuEntry[];
  } | null>(null);
  const closeMenu = useCallback(() => setMenu(null), []);
  const [drag, setDrag] = useState<Drag | null>(null);
  const press = (e: PointerEvent, item: TreeMove) => {
    if (e.button !== 0 || (e.target as Element).closest(".row-actions")) {
      return;
    }
    const x0 = e.clientX;
    const y0 = e.clientY;
    let held = false;
    let over: Place | undefined;
    const timer = setTimeout(() => {
      held = true;
      setDrag({ item, over });
    }, HOLD_MS);
    const move = (ev: globalThis.PointerEvent) => {
      if (!held) {
        // Moving before the hold ends is a click or a scroll, not a drag.
        if (Math.hypot(ev.clientX - x0, ev.clientY - y0) > 4) end();
        return;
      }
      const hit = hitAt(ev.clientX, ev.clientY);
      const next = hit && placeFor(treeNow.current, item, hit);
      if (JSON.stringify(next) === JSON.stringify(over)) return;
      over = next;
      setDrag({ item, over });
    };
    const up = () => {
      end();
      if (!held) return;
      // The click that follows the release would toggle the row it lands on.
      const swallow = (ev: Event) => ev.stopPropagation();
      window.addEventListener("click", swallow, { capture: true, once: true });
      setTimeout(() => window.removeEventListener("click", swallow, true));
      const to = over;
      if (!to) return;
      // A closed folder opens to show what went in.
      const opened = to.mark?.edge === "into" ? `f:${to.mark.id}` : null;
      if (opened) {
        setToggled((s) => {
          if (!s.has(opened)) return s;
          const next = new Set(s);
          next.delete(opened);
          return next;
        });
      }
      on.move(item, to.parentId, to.before);
    };
    const key = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") end();
    };
    const end = () => {
      clearTimeout(timer);
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", end);
      window.removeEventListener("keydown", key);
      if (held) setDrag(null);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", end);
    window.addEventListener("keydown", key);
  };
  const pathFolders = useMemo(() => {
    const parent = new Map(tree.folders.map((f) => [f.id, f.parentId]));
    const out = new Set<string>();
    let id = tree.connections.find((c) => c.id === activeId)?.folderId ?? null;
    while (id !== null && !out.has(id)) {
      out.add(id);
      id = parent.get(id) ?? null;
    }
    return out;
  }, [tree, activeId]);
  const ctx: Ctx = {
    tree,
    epoch,
    activeId,
    activeObject,
    pathFolders,
    pathDb: activeDb,
    dbs,
    revealOn,
    links,
    reconnects,
    filter: found && {
      ...found,
      open: overrides,
      toggle: (key) =>
        setOverrides((m) =>
          new Map(m).set(
            key,
            !(m.get(key) ?? foundNow.current?.through.has(key)),
          ),
        ),
    },
    lists,
    listed,
    setRevealOn: onRevealOn,
    keyEvent,
    revealed,
    keyEventDone: onKeyEventDone,
    selectedKey,
    selectKey,
    scrollTo,
    scrollToKey,
    scrollDone,
    keyEpochs,
    refreshes,
    actions: on,
    host,
    toggled,
    toggle,
    showMenu: (e, items) => {
      e.preventDefault();
      setMenu({ x: e.clientX, y: e.clientY, items });
    },
    drag,
    press,
  };
  const empty = tree.folders.length === 0 && tree.connections.length === 0;

  return (
    <>
      {!empty && (
        <search className="tree-filter">
          <span className="key-search">
            <Icon name="search" />
            <input
              ref={input}
              type="text"
              value={query}
              placeholder={t("tree.filterPlaceholder")}
              title={tip(t("tree.filterTip"), "common.focusTree")}
              aria-label={t("tree.filter")}
              spellCheck={false}
              onChange={(e) => search(e.target.value)}
              onKeyDown={(e) => {
                if (e.key !== "Escape" || e.nativeEvent.isComposing) return;
                e.preventDefault();
                // Rendered unfiltered first, so there is a row to land on.
                flushSync(() => search(""));
                nav.current?.querySelector<HTMLElement>(".row-main")?.focus();
              }}
            />
            {query && (
              <IconButton
                icon="close"
                label={t("tree.clearSearch")}
                onClick={() => search("")}
              />
            )}
          </span>
          <IconButton
            icon="collapse"
            label={t("tree.collapseAll")}
            onClick={collapseAll}
          />
        </search>
      )}
      <nav
        ref={nav}
        className={[
          "tree-scroll",
          // Rows off the shown tab's path dim, so the path stands out.
          activeId && "focus-path",
          drag && "dragging",
          drag?.over?.mark === null && "drop",
        ]
          .filter(Boolean)
          .join(" ")}
        aria-label={t("shell.connections")}
        data-drop=""
        // The empty area below the rows: what the header's + buttons do, at the root.
        onContextMenu={(e) => {
          if ((e.target as Element).closest("li")) return;
          ctx.showMenu(e, [
            {
              label: t("shell.newConnection"),
              onSelect: () => actions.newConnection(null),
            },
            {
              label: t("shell.newFolder"),
              onSelect: () => actions.newFolder(null),
            },
          ]);
        }}
      >
        {error && <ErrorBox error={error} />}
        {empty ? (
          !error && (
            <div className="tree-empty">
              <span className="tree-empty-tile">
                <Icon name="database" />
              </span>
              <h2>{t("tree.noConnections")}</h2>
              <p>{t("tree.noConnectionsHint")}</p>
              <div className="tree-empty-actions">
                <button
                  type="button"
                  className="btn primary"
                  onClick={() => actions.newConnection(null)}
                >
                  <Icon name="plus" /> {t("shell.newConnection")}
                </button>
                <button
                  type="button"
                  className="btn"
                  onClick={actions.importConnections}
                >
                  {t("conn.menu.import")}
                </button>
              </div>
            </div>
          )
        ) : (
          <ul className="tree">
            <Items parentId={null} depth={0} ctx={ctx} />
            {found?.shown.size === 0 && (
              <Note depth={0}>{t("tree.noMatches")}</Note>
            )}
          </ul>
        )}
        {menu && <ContextMenu {...menu} onClose={closeMenu} />}
      </nav>
    </>
  );
}

function Row({
  depth,
  label,
  icon,
  open,
  className,
  title,
  tags,
  meta,
  status,
  onClick,
  onDoubleClick,
  onContextMenu,
  onPointerDown,
  actions,
  match,
}: {
  depth: number;
  label: string;
  icon: ReactNode;
  /** undefined = leaf (no chevron). */
  open?: boolean;
  className?: string;
  title?: string;
  /** Small tags right after the name, such as PROD. */
  tags?: ReactNode;
  /** Trailing detail such as a key count. */
  meta?: ReactNode;
  /** At the row's far end: the connection's link dot. */
  status?: ReactNode;
  onClick: () => void;
  onDoubleClick?: () => void;
  onContextMenu?: (e: MouseEvent) => void;
  onPointerDown?: (e: PointerEvent) => void;
  actions?: ReactNode;
  /** The name filter: its hits in `label` are marked. */
  match?: RegExp;
}) {
  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: contextmenu bubbles up from the focused row button, so the menu key and Shift+F10 work too.
    <div
      className={className ? `row ${className}` : "row"}
      onContextMenu={onContextMenu}
      onPointerDown={onPointerDown}
    >
      <button
        type="button"
        className="row-main"
        style={{ paddingLeft: 6 + depth * 14 }}
        aria-expanded={open}
        title={title}
        onClick={onClick}
        onDoubleClick={onDoubleClick}
      >
        <span className="twisty">
          {open !== undefined && <Icon name="chevron" />}
        </span>
        {icon}
        <span className="row-label">
          {match
            ? label.split(match).map((part, i) =>
                // biome-ignore lint/suspicious/noArrayIndexKey: the parts of a split never move.
                i % 2 ? <mark key={i}>{part}</mark> : part,
              )
            : label}
        </span>
        {tags}
        {meta !== undefined && <span className="row-meta">{meta}</span>}
        {status}
      </button>
      {actions && <span className="row-actions">{actions}</span>}
    </div>
  );
}

function Note({
  depth,
  error,
  wrap,
  children,
}: {
  depth: number;
  error?: boolean;
  /** For a sentence the user must read whole: wraps instead of ending in an ellipsis. */
  wrap?: boolean;
  children: ReactNode;
}) {
  return (
    <li
      className={`tree-note${error ? " error" : ""}${wrap ? " wrap" : ""}`}
      style={{ paddingLeft: 26 + depth * 14 }}
    >
      {children}
    </li>
  );
}

/** Longer sibling lists render only the rows near the viewport. */
const LONG_LIST = 500;

/**
 * The leaf rows of one list. A long one renders those near the viewport and gives the others' height
 * to spacers. It also keeps the rows something needs while they are out of view: the first and last
 * (Tab enters the list there), the focused one with its neighbours (Tab moves on from it), and the
 * ones a reveal scrolls to (they scroll themselves into view).
 */
function LeafRows({
  nodes,
  before = 0,
  conn,
  depth,
  ctx,
}: {
  nodes: ObjectNode[];
  /** How many siblings come before these rows. */
  before?: number;
  conn: Connection;
  depth: number;
  ctx: Ctx;
}) {
  const count = nodes.length;
  const long = count > LONG_LIST;
  const top = useRef<HTMLLIElement>(null);
  const [view, setView] = useState<
    (RowRange & { rowHeight: number; focused: number }) | null
  >(null);
  useLayoutEffect(() => {
    const start = top.current;
    const scroller = start?.closest(".tree-scroll");
    if (!long || !start || !scroller) return;
    const measure = () => {
      const row = start.nextElementSibling?.querySelector(".row");
      const rowHeight = row?.getBoundingClientRect().height;
      // Settings or Help cover the sidebar.
      if (!rowHeight) return;
      const box = scroller.getBoundingClientRect();
      const li = document.activeElement?.closest("li");
      const next = {
        ...visibleRows(
          box.top - start.getBoundingClientRect().top,
          box.height,
          rowHeight,
          count,
        ),
        rowHeight,
        focused:
          li?.parentElement === start.parentElement
            ? Number(li?.ariaPosInSet) - 1 - before
            : -1,
      };
      // In this frame, before it paints: rendered later, the rows would show blank first.
      flushSync(() =>
        setView((v) =>
          v?.from === next.from &&
          v.to === next.to &&
          v.rowHeight === next.rowHeight &&
          v.focused === next.focused
            ? v
            : next,
        ),
      );
    };
    scroller.addEventListener("scroll", measure, { passive: true });
    // The list also moves without a scroll: the sidebar resizes, rows above it open, the font changes.
    const resized = new ResizeObserver(measure);
    resized.observe(scroller);
    const tree = start.closest(".tree");
    if (tree) resized.observe(tree);
    return () => {
      scroller.removeEventListener("scroll", measure);
      resized.disconnect();
    };
  }, [long, count, before]);

  const item = (i: number) => (
    <ObjectItem
      key={nodes[i].path.join("\0")}
      conn={conn}
      node={nodes[i]}
      depth={depth}
      ctx={ctx}
      at={long ? before + i + 1 : undefined}
      of={long ? before + count : undefined}
    />
  );
  if (!long) return nodes.map((_, i) => item(i));
  const out = [<li key="top" ref={top} aria-hidden="true" />];
  // Until the first row is measured there is no telling where the others go.
  const rows = view
    ? renderedRows(
        view,
        [
          0,
          count - 1,
          view.focused - 1,
          view.focused,
          view.focused + 1,
          nodes.findIndex((node) => isKey(ctx.scrollTo, conn, node)),
          nodes.findIndex((node) => isRevealed(ctx, conn, node)),
        ],
        count,
      )
    : [0];
  let next = 0;
  for (const i of rows) {
    if (view && i > next) {
      out.push(
        <li
          key={`gap ${next}`}
          aria-hidden="true"
          style={{ height: (i - next) * view.rowHeight }}
        />,
      );
    }
    out.push(item(i));
    next = i + 1;
  }
  return out;
}

function Items({
  parentId,
  depth,
  ctx,
}: {
  parentId: string | null;
  depth: number;
  ctx: Ctx;
}) {
  // The tree's own order, which the user sets by dragging.
  const shown = ctx.filter?.shown;
  const folders = ctx.tree.folders.filter(
    (f) => f.parentId === parentId && (!shown || shown.has(`f:${f.id}`)),
  );
  const conns = ctx.tree.connections.filter(
    (c) => c.folderId === parentId && (!shown || shown.has(`c:${c.id}`)),
  );
  return (
    <>
      {folders.map((f) => (
        <FolderItem key={f.id} folder={f} depth={depth} ctx={ctx} />
      ))}
      {conns.map((c) => (
        <ConnectionItem key={c.id} conn={c} depth={depth} ctx={ctx} />
      ))}
    </>
  );
}

interface FolderItemProps {
  folder: Folder;
  depth: number;
  ctx: Ctx;
}

function folderView({ folder, ctx }: FolderItemProps) {
  const mark = ctx.drag?.over?.mark;
  return {
    open: isOpen(ctx, `f:${folder.id}`, true),
    onPath: ctx.pathFolders.has(folder.id),
    drop: mark?.id === folder.id ? mark.edge : null,
    moving: ctx.drag?.item.id === folder.id,
    filtering: ctx.filter !== null,
    match: hits(ctx, folder.name),
  };
}

const FolderItem = memo(function FolderItem(props: FolderItemProps) {
  const { folder, depth, ctx } = props;
  const t = useT();
  const key = `f:${folder.id}`;
  const { open, onPath, drop, moving, match } = folderView(props);
  const on = ctx.actions;
  return (
    // Dropped anywhere in the folder off its rows, a moved item goes into it.
    <li data-drop={folder.id} data-move="folder" data-id={folder.id}>
      <Row
        depth={depth}
        open={open}
        icon={<Icon name="folder" />}
        label={folder.name}
        match={match}
        className={
          [onPath && "on-path", drop && `drop-${drop}`, moving && "moving"]
            .filter(Boolean)
            .join(" ") || undefined
        }
        onClick={() => flip(ctx, key)}
        onPointerDown={(e) =>
          ctx.press(e, {
            kind: "folder",
            id: folder.id,
            parentId: folder.parentId,
          })
        }
        onContextMenu={(e) =>
          ctx.showMenu(e, [
            {
              label: t("shell.newConnection"),
              onSelect: () => on.newConnection(folder.id),
            },
            {
              label: t("shell.newFolder"),
              onSelect: () => on.newFolder(folder.id),
            },
            {
              label: t("common.rename"),
              onSelect: () => on.editFolder(folder),
            },
            "separator",
            {
              label: t("common.delete"),
              danger: true,
              onSelect: () => on.deleteFolder(folder),
            },
          ])
        }
        actions={
          <>
            <IconButton
              icon="plus"
              label={t("tree.newConnIn", { name: folder.name })}
              onClick={() => on.newConnection(folder.id)}
            />
            <IconButton
              icon="folderPlus"
              label={t("tree.newFolderIn", { name: folder.name })}
              onClick={() => on.newFolder(folder.id)}
            />
            <IconButton
              icon="edit"
              label={t("tree.renameFolder", { name: folder.name })}
              onClick={() => on.editFolder(folder)}
            />
            <IconButton
              icon="trash"
              danger
              label={t("tree.deleteFolder", { name: folder.name })}
              onClick={() => on.deleteFolder(folder)}
            />
          </>
        }
      />
      {open && (
        <ul>
          <Items
            parentId={folder.id}
            depth={depth + 1}
            ctx={inside(ctx, key)}
          />
        </ul>
      )}
    </li>
  );
}, sameRow(folderView));

interface ConnectionItemProps {
  conn: Connection;
  depth: number;
  ctx: Ctx;
}

function connectionView({ conn, ctx }: ConnectionItemProps) {
  const open = isOpen(ctx, `c:${conn.id}`);
  const current = conn.id === ctx.activeId;
  const mark = ctx.drag?.over?.mark;
  return {
    open,
    current,
    // The connection is the end of the path when nothing below it is shown: collapsed, no database
    // in use, or (Redis) no key tab shown.
    end:
      current &&
      (!open ||
        (conn.kind === "redis"
          ? !ctx.activeObject?.startsWith(`${conn.id}\0`)
          : !ctx.pathDb)),
    link: ctx.links.get(conn.id),
    revealSeq:
      ctx.revealed?.connId === conn.id && ctx.revealed.path.length === 0
        ? ctx.revealed.seq
        : null,
    drop: mark?.id === conn.id ? mark.edge : null,
    moving: ctx.drag?.item.id === conn.id,
    filtering: ctx.filter !== null,
    match: hits(ctx, conn.name),
    // Its engine menu acts through it.
    host: ctx.host,
  };
}

const ConnectionItem = memo(function ConnectionItem(
  props: ConnectionItemProps,
) {
  const { conn, depth, ctx } = props;
  const t = useT();
  const key = `c:${conn.id}`;
  const { open, current, end, link, revealSeq, drop, moving, match } =
    connectionView(props);
  const on = ctx.actions;
  const li = useRef<HTMLLIElement>(null);
  useEffect(() => {
    if (revealSeq !== null) li.current?.scrollIntoView({ block: "nearest" });
  }, [revealSeq]);
  return (
    // Dropped off its row (on its tables or keys), a moved item goes into the connection's folder.
    <li
      ref={li}
      data-drop={conn.folderId ?? ""}
      data-move="conn"
      data-id={conn.id}
    >
      <Row
        depth={depth}
        open={open}
        icon={<EngineIcon kind={conn.kind} />}
        label={conn.name}
        match={match}
        className={
          [
            current && "on-path",
            end && "path-end",
            conn.production && "prod",
            drop && `drop-${drop}`,
            moving && "moving",
          ]
            .filter(Boolean)
            .join(" ") || undefined
        }
        onPointerDown={(e) =>
          ctx.press(e, { kind: "conn", id: conn.id, parentId: conn.folderId })
        }
        title={[conn.file ?? connAddress(conn), link && t(LINK_LABEL[link])]
          .filter(Boolean)
          .join(" · ")}
        tags={<ConnBadges conn={conn} />}
        status={
          link && (
            <span
              className={`conn-link ${link}`}
              role="img"
              aria-label={t(LINK_LABEL[link])}
            />
          )
        }
        onClick={() => {
          on.selectConnection(conn);
          // The first connection through an SSH tunnel asks whether to trust the server's host key.
          if (!open && needsHostKey(conn)) {
            on.trustHostKey(conn).then((ok) => ok && flip(ctx, key));
            return;
          }
          // An open but inactive connection is only activated, not collapsed.
          if (!open || current) flip(ctx, key);
        }}
        onContextMenu={(e) =>
          ctx.showMenu(
            e,
            joinGroups(
              [
                { label: t("tabs.new"), onSelect: () => on.newQuery(conn) },
                ...(link === "connected"
                  ? []
                  : [
                      {
                        label: t(
                          link === "failed" ? "tree.reconnect" : "tree.connect",
                        ),
                        onSelect: () => on.connect(conn),
                      },
                    ]),
                // A failed one too: otherwise its red mark and error stay until it reconnects.
                ...(link
                  ? [
                      {
                        label: t("tree.disconnect"),
                        onSelect: async () => {
                          // A refused disconnect (an open transaction the user keeps) leaves the row as it is.
                          if (!(await on.disconnect(conn))) return;
                          // Its listings were read before; they load again when reopened.
                          if (open) flip(ctx, key);
                        },
                      },
                    ]
                  : []),
              ],
              ENGINE_MENUS[conn.kind].connection?.(conn, ctx.host) ?? [],
              [
                {
                  label: t("common.edit"),
                  onSelect: () => on.editConnection(conn),
                },
                {
                  label: t("tree.duplicate"),
                  onSelect: () => on.duplicateConnection(conn),
                },
                {
                  label: t("common.delete"),
                  danger: true,
                  onSelect: () => on.deleteConnection(conn),
                },
              ],
              [
                {
                  label: t("common.refresh"),
                  onSelect: () => on.refresh(conn),
                },
              ],
            ),
          )
        }
      />
      {open &&
        (conn.kind === "redis" ? (
          <RedisBrowser
            key={bumps(ctx, conn.id)}
            conn={conn}
            depth={depth + 1}
            ctx={inside(ctx, key)}
          />
        ) : (
          <ObjectList
            key={bumps(ctx, conn.id)}
            conn={conn}
            path={ROOT}
            depth={depth + 1}
            ctx={inside(ctx, key)}
          />
        ))}
    </li>
  );
}, sameRow(connectionView));

function ObjectList({
  conn,
  path,
  depth,
  ctx,
}: {
  conn: Connection;
  path: string[];
  depth: number;
  ctx: Ctx;
}) {
  const t = useT();
  const listing = useObjects(conn.id, path, null);
  const { listed } = ctx;
  useEffect(() => {
    if (listing.items) listed(conn.id, path, listing.items);
  }, [listed, conn.id, path, listing.items]);
  // A list loaded before shows at once (the filter opens collapsed ones) while it is fetched again.
  const items =
    listing.items ??
    (listing.error ? undefined : ctx.lists.get(listKey(conn.id, path)));
  const shown = ctx.filter?.shown;
  const nodes = shown
    ? items?.filter((node) =>
        shown.has(`o:${conn.id}\0${node.path.join("\0")}`),
      )
    : items;
  return (
    <ul>
      {status(depth, { items, error: listing.error }, t("tree.empty")) ??
        // Only leaves are all of one height; an open database or schema is as high as its list.
        (nodes?.every((node) => node.leaf) ? (
          <LeafRows nodes={nodes} conn={conn} depth={depth} ctx={ctx} />
        ) : (
          nodes?.map((node) => (
            <ObjectItem
              key={node.path.join("\0")}
              conn={conn}
              node={node}
              depth={depth}
              ctx={ctx}
            />
          ))
        ))}
    </ul>
  );
}

interface ObjectItemProps {
  conn: Connection;
  node: ObjectNode;
  depth: number;
  ctx: Ctx;
  /** Its place among its siblings and their number, when not all of them are rendered. */
  at?: number;
  of?: number;
}

const isKey = (k: KeyRef | null, conn: Connection, node: ObjectNode) =>
  node.kind === "key" &&
  k?.connId === conn.id &&
  k.db === node.path[0] &&
  k.key === node.name;

/** A tab's "Reveal in sidebar" selects the row of its table, collection or database. */
const isRevealed = (
  { revealed }: Ctx,
  conn: Connection,
  { path }: ObjectNode,
) =>
  revealed?.connId === conn.id &&
  revealed.path.length === path.length &&
  path.every((name, i) => name === revealed.path[i]);

function objectView({ conn, node, ctx }: ObjectItemProps) {
  const id = `${conn.id}\0${node.path.join("\0")}`;
  const open =
    !node.leaf &&
    isOpen(ctx, `o:${id}`, conn.kind === "sqlite" && node.kind === "database");
  const current =
    node.kind === "database" &&
    conn.id === ctx.activeId &&
    node.path[0] === ctx.pathDb;
  // The table, collection or Redis key the shown tab came from.
  const isObject = id === ctx.activeObject;
  const below = !!ctx.activeObject?.startsWith(`${id}\0`);
  // A PostgreSQL schema is on the path when the shown tab's table is in it.
  const onPath = current || (node.kind === "schema" && below);
  return {
    open,
    current,
    onPath: onPath || isObject,
    end: isObject || (onPath && (!open || !below)),
    // Redis keys: the one a command revealed (`selectedKey`), and the one a reveal scrolls to.
    picked: isKey(ctx.selectedKey, conn, node),
    scrollSeq: isKey(ctx.scrollTo, conn, node)
      ? (ctx.scrollTo?.seq ?? null)
      : null,
    revealSeq: isRevealed(ctx, conn, node) ? (ctx.revealed?.seq ?? null) : null,
    // Whether a click closes an open database; a leaf's click does not ask.
    activeHere:
      !node.leaf && conn.id === ctx.activeId && ctx.activeObject !== null,
    filtering: ctx.filter !== null,
    match: hits(ctx, node.name),
    // Its context menu acts through it.
    host: ctx.host,
  };
}

const ObjectItem = memo(function ObjectItem(props: ObjectItemProps) {
  const { conn, node, depth, ctx, at, of } = props;
  const t = useT();
  const key = `o:${conn.id}\0${node.path.join("\0")}`;
  const {
    open,
    current,
    onPath,
    end,
    picked,
    scrollSeq,
    revealSeq,
    activeHere,
    match,
  } = objectView(props);
  const on = ctx.actions;
  const ref: KeyRef | null =
    node.kind === "key"
      ? { connId: conn.id, db: node.path[0], key: node.name }
      : null;
  const li = useRef<HTMLLIElement>(null);
  const { scrollDone } = ctx;
  useEffect(() => {
    if (scrollSeq === null) return;
    li.current?.scrollIntoView({ block: "nearest" });
    scrollDone();
  }, [scrollSeq, scrollDone]);
  useEffect(() => {
    if (revealSeq !== null) li.current?.scrollIntoView({ block: "nearest" });
  }, [revealSeq]);
  return (
    <li ref={li} aria-posinset={at} aria-setsize={of}>
      <Row
        depth={depth}
        open={node.leaf ? undefined : open}
        icon={
          node.kind === "key" ? (
            <KeyType type={node.meta} />
          ) : (
            <Icon name={node.kind} />
          )
        }
        label={node.name}
        match={match}
        className={
          [
            onPath && "on-path",
            end && "path-end",
            // Following the shown tab (negative seqs) only scrolls; "Reveal in sidebar" also selects.
            (picked || (revealSeq !== null && revealSeq > 0)) && "selected",
          ]
            .filter(Boolean)
            .join(" ") || undefined
        }
        title={
          node.leaf
            ? node.kind === "key"
              ? `${node.name}\n${t("tree.keyHint")}`
              : `${node.name}\n${t("tree.leafHint")}`
            : undefined
        }
        onClick={() => {
          // Leaves open on double-click (a Redis key also previews on a click); databases become the current one.
          if (node.leaf) {
            if (ref) {
              ctx.selectKey(ref);
              on.openObject(conn, node, true);
            }
            return;
          }
          // A schema opens and closes, and the shown query tab takes it as its default schema.
          if (node.kind === "schema") {
            on.selectObject(conn, node);
            flip(ctx, key);
            return;
          }
          on.selectObject(conn, node);
          // An open database closes when it already is the current one, or cannot become it (the shown tab came from a table and keeps its database).
          if (!open || current || activeHere) flip(ctx, key);
        }}
        onDoubleClick={node.leaf ? () => on.openObject(conn, node) : undefined}
        onContextMenu={(e) =>
          ctx.showMenu(e, objectMenu(conn, node, on, ctx.host))
        }
        actions={
          node.leaf && (
            <IconButton
              icon="play"
              label={t(node.kind === "key" ? "tree.open" : "tree.openQuery", {
                name: node.name,
              })}
              onClick={() => on.openObject(conn, node)}
            />
          )
        }
      />
      {open && (
        <ObjectList
          key={bumps(ctx, conn.id, node.path[0])}
          conn={conn}
          path={node.path}
          depth={depth + 1}
          ctx={inside(ctx, key)}
        />
      )}
    </li>
  );
}, sameRow(objectView));

interface Listing {
  items?: ObjectNode[];
  /** A Redis key listing only: why it stops short of the matching keys. */
  truncated?: KeyList["truncated"];
  /** The key cap `truncated: "limit"` refers to. */
  limit?: number;
  error?: string;
}

/** A key search; only a Redis key listing has one. An object, so pressing Enter on unchanged text still refetches. */
interface Search {
  text: string | null;
}

function useObjects(
  id: string,
  path: string[],
  search: Search | null,
  epoch = 0,
): Listing {
  const [listing, setListing] = useState<Listing>({});
  const seenEpoch = useRef(epoch);
  useEffect(() => {
    let live = true;
    // A refresh keeps the current items on screen (and the scroll position) until new ones arrive.
    if (seenEpoch.current === epoch) setListing({});
    seenEpoch.current = epoch;
    const load: Promise<Listing> = search
      ? api
          .redisListKeys(id, path[0], search.text)
          .then(({ keys, truncated, limit }) => ({
            items: keys,
            truncated,
            limit,
          }))
      : api.listObjects(id, path).then((items) => ({ items }));
    load.then(
      (loaded) => {
        if (live) setListing(loaded);
      },
      (e) => {
        if (live) setListing({ error: toAppError(e).message });
      },
    );
    return () => {
      live = false;
    };
  }, [id, path, search, epoch]);
  return listing;
}

/** Error, loading and empty notes; null once there is something to list. */
function status(depth: number, { items, error }: Listing, empty: string) {
  if (error)
    return (
      <Note depth={depth} error>
        {error}
      </Note>
    );
  if (!items) return <Note depth={depth}>{t("common.loading")}</Note>;
  if (items.length === 0) return <Note depth={depth}>{empty}</Note>;
  return null;
}

const NO_SEARCH: Search = { text: null };

/** Keys that commands created or deleted since the listing was fetched, so the tree stays right without refetching it; a refetch starts over. */
interface KeyEdits {
  db: string;
  added: ObjectNode[];
  gone: ReadonlySet<string>;
}

const keyEditsFor = (e: KeyEdits, db: string): KeyEdits =>
  e.db === db ? e : { db, added: [], gone: new Set() };

function withKey(
  e: KeyEdits,
  db: string,
  listed: ObjectNode[],
  name: string,
  type: string,
): KeyEdits {
  const cur = keyEditsFor(e, db);
  const gone = new Set(cur.gone);
  gone.delete(name);
  const known =
    listed.some((n) => n.name === name) ||
    cur.added.some((n) => n.name === name);
  const node: ObjectNode = {
    name,
    path: [db, name],
    kind: "key",
    leaf: true,
    meta: type,
  };
  return { db, gone, added: known ? cur.added : [...cur.added, node] };
}

function withoutKeys(e: KeyEdits, db: string, names: string[]): KeyEdits {
  const cur = keyEditsFor(e, db);
  return {
    db,
    added: cur.added.filter((n) => !names.includes(n.name)),
    gone: new Set([...cur.gone, ...names]),
  };
}

/** The fetched keys with the edits applied. A search lists only what matches it, so created keys are not added then. */
function patched(
  items: ObjectNode[] | undefined,
  e: KeyEdits,
  db: string,
  adding: boolean,
) {
  if (!items || e.db !== db) return items;
  const kept =
    e.gone.size > 0 ? items.filter((n) => !e.gone.has(n.name)) : items;
  if (!adding || e.added.length === 0) return kept;
  const have = new Set(items.map((n) => n.name));
  return [...kept, ...e.added.filter((n) => !have.has(n.name))];
}

/** Redis: a database picker and key search above the keys, grouped into `:` folders. */
function RedisBrowser({
  conn,
  depth,
  ctx,
}: {
  conn: Connection;
  depth: number;
  ctx: Ctx;
}) {
  const t = useT();
  const [search, setSearch] = useState(NO_SEARCH);
  // Only the sidebar changes this database; the shown tab's own database does not matter here.
  const db = redisDb(conn, ctx.dbs[conn.id]);
  const dbPath = useMemo(() => [db], [db]);
  const epoch = ctx.keyEpochs[conn.id];
  const dbs = useObjects(conn.id, ROOT, null, epoch);
  const keys = useObjects(conn.id, dbPath, search, epoch);
  const [edits, setEdits] = useState<KeyEdits>({
    db,
    added: [],
    gone: new Set(),
  });
  // A listing fresh from the server already holds what the commands did: the edits start over.
  useEffect(() => {
    if (keys.items) setEdits((e) => ({ db: e.db, added: [], gone: new Set() }));
  }, [keys.items]);
  const searchText = search.text;
  const nodes = useMemo(
    () => patched(keys.items, edits, db, searchText === null),
    [keys.items, edits, db, searchText],
  );
  const root = useMemo(() => nodes && groupKeys(nodes), [nodes]);
  const options = dbs.items ?? [];

  // A command or key tab touched a key of this database: patch the list, and scroll to the key on a reveal.
  const { keyEvent, keyEventDone, scrollToKey } = ctx;
  useEffect(() => {
    if (!keyEvent || keyEvent.connId !== conn.id || keyEvent.db !== db) return;
    if (!keys.items && !keys.error) return;
    keyEventDone(keyEvent.seq);
    const { key, creates, removes, reveal } = keyEvent;
    const items = keys.items ?? [];
    if (removes.length > 0) setEdits((e) => withoutKeys(e, db, removes));
    if (key === null) return;
    const settle = (type: string | null) => {
      if (type !== null && searchText === null) {
        setEdits((e) => withKey(e, db, items, key, type));
      }
      if (reveal) scrollToKey({ connId: conn.id, db, key });
    };
    if (items.some((n) => n.name === key)) settle(null);
    else if (creates !== null) settle(creates);
    else if (reveal && searchText === null) {
      // Not in the loaded keys (more than the limit, or made elsewhere): add it if the server has it.
      api.redisKeyInfo(conn.id, db, key).then(
        (info) => settle(info.type),
        () => {},
      );
    }
  }, [
    keyEvent,
    keyEventDone,
    scrollToKey,
    keys.items,
    keys.error,
    conn.id,
    db,
    searchText,
  ]);

  const pick = (index: string) => {
    ctx.actions.selectObject(conn, {
      name: `db${index}`,
      path: [index],
      kind: "database",
      leaf: false,
      meta: null,
    });
  };

  return (
    <ul>
      <li
        className="key-toolbar"
        style={{ paddingLeft: 6 + depth * 14 }}
        onContextMenu={(e) => {
          // The search field keeps its own menu (copy, paste).
          if ((e.target as Element).closest("input")) return;
          const items = ENGINE_MENUS.redis.database?.(conn, db, ctx.host) ?? [];
          if (items.length > 0) ctx.showMenu(e, items);
        }}
      >
        <select
          value={db}
          aria-label={t("conn.field.database")}
          onChange={(e) => pick(e.target.value)}
        >
          {!options.some((n) => n.path[0] === db) && (
            <option value={db}>db{db}</option>
          )}
          {options.map((n) => (
            <option key={n.path[0]} value={n.path[0]}>
              {n.meta && n.meta !== "0" ? `${n.name} (${n.meta})` : n.name}
            </option>
          ))}
        </select>
        <button
          type="button"
          className="btn compact"
          title={t("tree.createKey", { db })}
          onClick={() => ctx.actions.newKey(conn, db)}
        >
          <Icon name="plus" />
          {t("tree.newKey")}
        </button>
        <button
          type="button"
          className="btn compact toggle"
          aria-pressed={ctx.revealOn}
          aria-label={t("tree.reveal")}
          title={t("tree.revealTip")}
          onClick={() => ctx.setRevealOn(!ctx.revealOn)}
        >
          <Icon name="locate" />
        </button>
        <KeySearch filtered={search.text !== null} onSearch={setSearch} />
      </li>
      {dbs.error && !keys.error && (
        <Note depth={depth} error>
          {dbs.error}
        </Note>
      )}
      {status(
        depth,
        { items: nodes, error: keys.error },
        search.text ? t("tree.noKeysMatch") : t("tree.noKeys"),
      ) ?? (
        <>
          {keys.truncated && (
            <Note depth={depth} wrap>
              {keys.truncated === "limit"
                ? t("tree.keyLimit", {
                    n: (keys.limit ?? 0).toLocaleString(locale()),
                  })
                : t("tree.keyBudget")}
            </Note>
          )}
          {root && (
            <KeyFolderItems
              conn={conn}
              db={db}
              folder={root}
              depth={depth}
              ctx={ctx}
            />
          )}
        </>
      )}
    </ul>
  );
}

function KeySearch({
  filtered,
  onSearch,
}: {
  filtered: boolean;
  onSearch: (search: Search) => void;
}) {
  const t = useT();
  const [text, setText] = useState("");
  const submit = (value: string) => {
    setText(value);
    onSearch({ text: value.trim() || null });
  };
  return (
    <span className="key-search">
      <Icon name="search" />
      <input
        type="text"
        value={text}
        placeholder={t("tree.searchPlaceholder")}
        title={t("tree.searchTip")}
        aria-label={t("tree.search")}
        spellCheck={false}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") submit(text);
          else if (e.key === "Escape" && (text || filtered)) submit("");
        }}
      />
      {(text || filtered) && (
        <IconButton
          icon="close"
          label={t("tree.clearSearch")}
          onClick={() => submit("")}
        />
      )}
    </span>
  );
}

interface KeyFolder {
  name: string;
  /** Full prefix with the trailing ":", e.g. "cache:item:"; unique within a database. */
  prefix: string;
  /** Keys anywhere below this folder. */
  count: number;
  folders: KeyFolder[];
  keys: ObjectNode[];
}

const natural = new Intl.Collator(undefined, { numeric: true });
const byNatural = (a: { name: string }, b: { name: string }) =>
  natural.compare(a.name, b.name);

/** Folders by `:`; a key that is also a prefix of others shows as a leaf and a folder. */
function groupKeys(nodes: ObjectNode[]): KeyFolder {
  const root: KeyFolder = {
    name: "",
    prefix: "",
    count: nodes.length,
    folders: [],
    keys: [],
  };
  const all = new Map<string, KeyFolder>();
  for (const node of nodes) {
    const parts = node.name.split(":");
    let folder = root;
    let prefix = "";
    for (const part of parts.slice(0, -1)) {
      prefix += `${part}:`;
      let next = all.get(prefix);
      if (!next) {
        next = { name: part, prefix, count: 0, folders: [], keys: [] };
        all.set(prefix, next);
        folder.folders.push(next);
      }
      next.count++;
      folder = next;
    }
    folder.keys.push(node);
  }
  for (const folder of [root, ...all.values()]) {
    folder.folders.sort(byNatural);
    folder.keys.sort(byNatural);
  }
  return root;
}

interface FolderProps {
  conn: Connection;
  db: string;
  folder: KeyFolder;
  depth: number;
  ctx: Ctx;
}

function KeyFolderItems({ conn, db, folder, depth, ctx }: FolderProps) {
  return (
    <>
      {folder.folders.map((f) => (
        <KeyFolderItem
          key={f.prefix}
          conn={conn}
          db={db}
          folder={f}
          depth={depth}
          ctx={ctx}
        />
      ))}
      <LeafRows
        nodes={folder.keys}
        before={folder.folders.length}
        conn={conn}
        depth={depth}
        ctx={ctx}
      />
    </>
  );
}

function keyFolderView({ conn, db, folder, ctx }: FolderProps) {
  return {
    open: ctx.toggled.has(`k:${conn.id}\0${db}\0${folder.prefix}`),
    // A folder holding the shown key tab's key is on its path; collapsed, it is the path's end.
    onPath: !!ctx.activeObject?.startsWith(
      `${conn.id}\0${db}\0${folder.prefix}`,
    ),
    // Its context menu acts through it.
    host: ctx.host,
  };
}

const KeyFolderItem = memo(function KeyFolderItem(props: FolderProps) {
  const { conn, db, folder, depth, ctx } = props;
  const key = `k:${conn.id}\0${db}\0${folder.prefix}`;
  const { open, onPath } = keyFolderView(props);
  return (
    <li>
      <Row
        depth={depth}
        open={open}
        icon={<Icon name="folder" />}
        className={onPath ? (open ? "on-path" : "on-path path-end") : undefined}
        label={folder.name || '""'}
        title={`${folder.prefix}*`}
        meta={`(${folder.count})`}
        onClick={() => ctx.toggle(key)}
        onContextMenu={(e) => {
          const items =
            ENGINE_MENUS.redis.keyFolder?.(conn, db, folder.prefix, ctx.host) ??
            [];
          if (items.length > 0) ctx.showMenu(e, items);
        }}
      />
      {open && (
        <ul>
          <KeyFolderItems
            conn={conn}
            db={db}
            folder={folder}
            depth={depth + 1}
            ctx={ctx}
          />
        </ul>
      )}
    </li>
  );
}, sameRow(keyFolderView));
