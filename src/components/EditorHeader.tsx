import type { ReactNode } from "react";
import { useT } from "../lib/i18n";
import { tip, useKeymap } from "../lib/keymap";
import type { Connection } from "../lib/types";
import { connAddress, KIND_LABEL } from "../lib/util";
import { ConnBadges } from "./connections/ConnBadges";
import { EngineIcon, Icon, IconButton } from "./Icon";

/** The connection chip's tooltip: the engine and where it listens, or a SQLite file's path. */
const chipTitle = (c: Connection) =>
  c.kind === "sqlite"
    ? (c.file ?? undefined)
    : `${KIND_LABEL[c.kind]} · ${connAddress(c)}`;

/**
 * The top row of the editor card (a query tab's editor, the Redis CLI): the connection and
 * database the tab runs in, the connection's badges, and the tab's actions (`children`) at the
 * right end. Nothing else on the screen says where a query tab runs.
 */
export function EditorHeader({
  conn,
  db,
  children,
}: {
  conn: Connection;
  /** The database as the tab names it: `shop`, `db0`, a SQLite file. */
  db: string;
  children: ReactNode;
}) {
  return (
    <div className="editor-head">
      <span className="editor-chip" title={chipTitle(conn)}>
        <EngineIcon kind={conn.kind} />
        <span className="editor-chip-name">{conn.name}</span>
      </span>
      <span className="editor-slash" aria-hidden="true">
        /
      </span>
      <span className="editor-chip">
        <Icon name="database" />
        <span className="editor-chip-name">{db}</span>
      </span>
      <ConnBadges conn={conn} />
      <span className="spacer" />
      <div className="editor-actions">{children}</div>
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
