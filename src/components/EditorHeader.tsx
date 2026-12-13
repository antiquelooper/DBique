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

/**
 * The top row of the editor card (a query tab's editor, the Redis CLI) and of a Redis key tab:
 * the connection and database the tab runs in, the connection's badges, and the tab's actions
 * (`children`) at the right end. Nothing else on the screen says where a tab runs. The database
 * chip picks the tab's database when there is a `picker`.
 */
export function EditorHeader({
  conn,
  db,
  picker,
  children,
}: {
  conn: Connection;
  /** The database as the tab names it: `shop`, `db0`, a SQLite file. */
  db: string;
  picker?: DbPicker;
  children: ReactNode;
}) {
  return (
    <div className="editor-head">
      <span
        className="editor-chip"
        title={`${conn.name}\n${chipTitle(conn) ?? ""}`.trim()}
      >
        <EngineIcon kind={conn.kind} />
        <span className="editor-chip-name">{conn.name}</span>
      </span>
      <DbChip conn={conn} db={db} picker={picker} />
      <ConnBadges conn={conn} />
      <span className="spacer" />
      <div className="editor-actions">{children}</div>
    </div>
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
  const [menu, setMenu] = useState<{
    x: number;
    y: number;
    items: MenuEntry[];
  } | null>(null);
  const close = useCallback(() => setMenu(null), []);
  // The menu's picks run later than the render that opened it: a run may have started since.
  const busy = useRef(false);
  busy.current = picker?.busy === true;
  const name = (
    <>
      <Icon name="database" />
      <span className="editor-chip-name">{db}</span>
    </>
  );
  if (!picker)
    return (
      <span className="editor-chip" title={db}>
        {name}
      </span>
    );
  const redis = conn.kind === "redis";
  // The tree's own listing, so the menu names what the tree shows (Redis: `db3`, with its key count).
  const open = async (box: DOMRect) => {
    try {
      const nodes = await api.listObjects(conn.id, [], null);
      setMenu({
        x: box.left,
        y: box.bottom,
        items: nodes.map((n) => ({
          label:
            redis && n.meta && n.meta !== "0"
              ? `${n.name} (${n.meta})`
              : n.name,
          checked: n.name === db,
          onSelect: () => {
            if (!busy.current) picker.onPick(redis ? n.path[0] : n.name);
          },
        })),
      });
    } catch (e) {
      picker.host.notify(toAppError(e).message, "error");
    }
  };
  return (
    <>
      <button
        type="button"
        className="editor-chip"
        // The name first: a narrow card cuts it short.
        title={`${db}\n${t(redis ? "tabs.dbPickRedis" : "tabs.dbPick")}`}
        aria-haspopup="menu"
        aria-expanded={menu !== null}
        disabled={picker.busy}
        onClick={(e) => void open(e.currentTarget.getBoundingClientRect())}
      >
        {name}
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
