import type { Host } from "../../lib/host";
import { t } from "../../lib/i18n";
import type { Connection, ObjectNode } from "../../lib/types";
import type { MenuEntry } from "../ContextMenu";

export const pgRolesMenus = {
  connection: (conn: Connection, host: Host): MenuEntry[] => [
    {
      label: t("pgroles.menu"),
      onSelect: () =>
        host.openPanel({
          connId: conn.id,
          panel: "postgres.roles",
          title: { key: "pgroles.menu" },
        }),
    },
  ],
  database: (conn: Connection, db: string, host: Host): MenuEntry[] => [
    {
      label: t("pgroles.extensionsMenu"),
      onSelect: () =>
        host.openPanel({
          connId: conn.id,
          db,
          panel: "postgres.extensions",
          title: { key: "pgroles.extTab", params: { db } },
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
