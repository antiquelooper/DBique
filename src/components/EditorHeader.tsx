import { type ReactNode, useCallback, useRef, useState } from "react";
import { api } from "../lib/api";
import type { Host } from "../lib/host";
import { useT } from "../lib/i18n";
import { tip, useKeymap } from "../lib/keymap";
import type { Connection } from "../lib/types";
import { connAddress, KIND_LABEL, toAppError } from "../lib/util";
import { ContextMenu, type MenuEntry } from "./ContextMenu";
import { ConnBadges } from "./connections/ConnBadges";
import { EngineIcon, Icon, IconButton } from "./Icon";

/** The connection chip's tooltip: the engine and where it listens, or a SQLite file's path. */
const chipTitle = (c: Connection) =>
  c.kind === "sqlite"
    ? (c.file ?? undefined)
    : `${KIND_LABEL[c.kind]} · ${connAddress(c)}`;

/** Makes the database chip a picker of the tab's database. */
export interface DbPicker {
  host: Host;
  /** A run reads the tab's database when it starts and a `USE` moves it when it ends: a pick in between would be lost or split the run. */
  busy: boolean;
  /** `db` is a Redis database's number, else a database's name. */
  onPick: (db: string) => void;
}

/** PostgreSQL: adds a chip that picks the tab's default schema, the one put first in `search_path` for its runs. */
export interface SchemaPicker {
  host: Host;
  /** Same as `DbPicker.busy`: a run reads the schema when it starts. */
  busy: boolean;
  /** The database the schemas are listed from. */
  db: string;
  /** Null follows the server's `search_path`. */
  schema: string | null;
  onPick: (schema: string | null) => void;
}

/** MySQL, PostgreSQL, SQLite: the Keep session toggle and, while a transaction is open on that session, its Commit and Rollback. */
export interface SessionControls {
  keep: boolean;
  /** A run or a page is out: the session is in use. */
  busy: boolean;
  /** A transaction is open on the kept session. */
  txn: boolean;
  onKeep: (on: boolean) => void;
  onFinish: (commit: boolean) => void;
}

/**
 * The top row of the editor card (a query tab's editor, the Redis CLI) and of a Redis key tab:
 * the connection and database the tab runs in (and for PostgreSQL its schema), the connection's
 * badges, and the tab's actions (`children`) at the right end. Nothing else on the screen says
 * where a tab runs. The database chip picks the tab's database when there is a `picker`.
 */
export function EditorHeader({
  conn,
  db,
  picker,
  schema,
  session,
  children,
}: {
  conn: Connection;
  /** The database as the tab names it: `shop`, `db0`, a SQLite file. */
  db: string;
  picker?: DbPicker;
  schema?: SchemaPicker;
  session?: SessionControls;
  children: ReactNode;
}) {
  return (
    <div className="editor-head">
      {/* Where the tab runs: the chips ellipsize when the card is narrow, the badges never shrink. The tools wrap below it when both do not fit. */}
      <div className="editor-id">
        <span
          className="editor-chip"
          title={`${conn.name}\n${chipTitle(conn) ?? ""}`.trim()}
        >
          <EngineIcon kind={conn.kind} />
          <span className="editor-chip-name">{conn.name}</span>
        </span>
        <DbChip conn={conn} db={db} picker={picker} />
        {schema && <SchemaChip conn={conn} picker={schema} />}
        <ConnBadges conn={conn} />
      </div>
      <div className="editor-tools">
        {session && <SessionBar session={session} />}
        <div className="editor-actions">{children}</div>
      </div>
    </div>
  );
}

/** A choice of a chip's menu. */
interface Choice {
  label: string;
  checked: boolean;
  pick: () => void;
}

/** A chip that opens a menu of choices, read when it opens. A pick made while `busy` is ignored. */
function PickChip({
  icon,
  name,
  title,
  busy,
  host,
  load,
}: {
  icon: "database" | "schema";
  name: string;
  title: string;
  busy: boolean;
  host: Host;
  load: () => Promise<Choice[]>;
}) {
  const [menu, setMenu] = useState<{
    x: number;
    y: number;
    items: MenuEntry[];
  } | null>(null);
  const close = useCallback(() => setMenu(null), []);
  // The menu's picks run later than the render that opened it: a run may have started since.
  const stale = useRef(false);
  stale.current = busy;
  const open = async (box: DOMRect) => {
    try {
      const choices = await load();
      setMenu({
        x: box.left,
        y: box.bottom,
        items: choices.map((c) => ({
          label: c.label,
          checked: c.checked,
          onSelect: () => {
            if (!stale.current) c.pick();
          },
        })),
      });
    } catch (e) {
      host.notify(toAppError(e).message, "error");
    }
  };
  return (
    <>
      <button
        type="button"
        className="editor-chip"
        // The name first: a narrow card cuts it short.
        title={title}
        aria-haspopup="menu"
        aria-expanded={menu !== null}
        disabled={busy}
        onClick={(e) => void open(e.currentTarget.getBoundingClientRect())}
      >
        <Icon name={icon} />
        <span className="editor-chip-name">{name}</span>
        <Icon name="down" />
      </button>
      {menu && (
        <ContextMenu
          x={menu.x}
          y={menu.y}
          items={menu.items}
          className="db-menu"
          onClose={close}
        />
      )}
    </>
  );
}

function DbChip({
  conn,
  db,
  picker,
}: {
  conn: Connection;
  db: string;
  picker?: DbPicker;
}) {
  const t = useT();
  if (!picker)
    return (
      <span className="editor-chip" title={db}>
        <Icon name="database" />
        <span className="editor-chip-name">{db}</span>
      </span>
    );
  const redis = conn.kind === "redis";
  return (
    <PickChip
      icon="database"
      name={db}
      title={`${db}\n${t(redis ? "tabs.dbPickRedis" : "tabs.dbPick")}`}
      busy={picker.busy}
      host={picker.host}
      // The tree's own listing, so the menu names what the tree shows (Redis: `db3`, with its key count).
      load={async () =>
        (await api.listObjects(conn.id, [], null)).map((n) => ({
          label:
            redis && n.meta && n.meta !== "0"
              ? `${n.name} (${n.meta})`
              : n.name,
          checked: n.name === db,
          pick: () => picker.onPick(redis ? n.path[0] : n.name),
        }))
      }
    />
  );
}

function SchemaChip({
  conn,
  picker,
}: {
  conn: Connection;
  picker: SchemaPicker;
}) {
  const t = useT();
  const { schema, db } = picker;
  const none = t("run.defaultDb");
  return (
    <PickChip
      icon="schema"
      name={schema ?? none}
      title={`${schema ?? none}\n${t("pgsession.schemaPick")}`}
      busy={picker.busy}
      host={picker.host}
      load={async () => [
        {
          label: none,
          checked: schema === null,
          pick: () => picker.onPick(null),
        },
        ...(await api.listObjects(conn.id, [db], null)).map((n) => ({
          label: n.name,
          checked: n.name === schema,
          pick: () => picker.onPick(n.name),
        })),
      ]}
    />
  );
}

/** Keep session, and the open transaction of the kept session with what ends it. */
function SessionBar({ session }: { session: SessionControls }) {
  const t = useT();
  return (
    <div className="editor-session">
      {session.txn && (
        <>
          {/* A narrow card keeps only the dot, and Commit and Rollback as icons (CSS). */}
          <span
            className="editor-txn warn"
            role="status"
            aria-label={t("pgsession.txn")}
            title={t("pgsession.txnTip")}
          >
            <span className="editor-txn-dot" aria-hidden="true">
              ●
            </span>
            <span className="editor-txn-text">{t("pgsession.txn")}</span>
          </span>
          <button
            type="button"
            className="btn compact"
            title={t("pgsession.commit")}
            aria-label={t("pgsession.commit")}
            disabled={session.busy}
            onClick={() => session.onFinish(true)}
          >
            <span className="session-icon">
              <Icon name="check" />
            </span>
            <span className="session-text">{t("pgsession.commit")}</span>
          </button>
          <button
            type="button"
            className="btn compact"
            title={t("pgsession.rollback")}
            aria-label={t("pgsession.rollback")}
            disabled={session.busy}
            onClick={() => session.onFinish(false)}
          >
            <span className="session-icon">
              <Icon name="undo" />
            </span>
            <span className="session-text">{t("pgsession.rollback")}</span>
          </button>
        </>
      )}
      <button
        type="button"
        className="btn compact toggle"
        aria-pressed={session.keep}
        title={t("pgsession.keepTip")}
        disabled={session.busy}
        onClick={() => session.onKeep(!session.keep)}
      >
        {t("pgsession.keep")}
      </button>
    </div>
  );
}

/** The header's History icon: pressed while the history panel is open. */
export function HistoryToggle({
  open,
  onToggle,
}: {
  open: boolean;
  onToggle: () => void;
}) {
  const t = useT();
  useKeymap();
  return (
    <IconButton
      icon="history"
      label={tip(t("history.tip"), "common.history")}
      pressed={open}
      onClick={onToggle}
    />
  );
}
