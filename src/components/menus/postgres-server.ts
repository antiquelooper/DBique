import type { Host } from "../../lib/host";
import type { TextKey } from "../../lib/i18n";
import { t } from "../../lib/i18n";
import type { Connection, ObjectNode } from "../../lib/types";
import type { MenuEntry } from "../ContextMenu";

const panelEntry = (
  conn: Connection,
  host: Host,
  key: TextKey,
  panel: string,
): MenuEntry => ({
  label: t(key),
  onSelect: () => host.openPanel({ connId: conn.id, panel, title: { key } }),
});

export const pgServerMenus = {
  connection: (conn: Connection, host: Host): MenuEntry[] => [
    panelEntry(conn, host, "menus.serverInfo", "postgres.server"),
    panelEntry(conn, host, "pgserver.activity", "postgres.activity"),
  ],
  database: (conn: Connection, db: string, host: Host): MenuEntry[] => [
    {
      label: t("pgserver.notifications"),
      // One notifications tab per database: LISTEN and NOTIFY belong to a database.
      onSelect: () =>
        host.openPanel({
          connId: conn.id,
          db,
          panel: "postgres.notify",
          // Tabs of two connections to databases of the same name must tell apart.
          title: {
            key: "pgserver.notifyTab",
            params: { conn: conn.name, db },
          },
          key: db,
        }),
    },
  ],
  schema: (
    _conn: Connection,
    _db: string,
    _schema: string,
    _host: Host,
  ): MenuEntry[] => [],
  object: (
    _conn: Connection,
    _node: ObjectNode,
    _host: Host,
  ): MenuEntry[] => [],
};
