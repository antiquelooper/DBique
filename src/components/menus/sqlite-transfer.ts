import { api } from "../../lib/api";
import type { Host } from "../../lib/host";
import { locale, t } from "../../lib/i18n";
import type { Connection, ExportFormat, ObjectNode } from "../../lib/types";
import { formatBytes } from "../../lib/util";
import type { MenuEntry } from "../ContextMenu";
import { attempt } from "./attempt";
import { importCsv } from "./mysql-import";

function exportAs(
  conn: Connection,
  schema: string,
  table: string,
  host: Host,
  format: ExportFormat,
  label: string,
): MenuEntry {
  return {
    label,
    onSelect: () => {
      const requestId = crypto.randomUUID();
      void host.background(
        t("menus.exportingTable", { table }),
        t("menus.exportFailed"),
        async () => {
          const r = await api.sqliteExportTable(
            conn.id,
            requestId,
            schema,
            table,
            format,
          );
          return (
            r &&
            t("menus.exportedTable", {
              n: r.rows.toLocaleString(locale()),
              size: formatBytes(r.bytes),
              path: r.path,
            })
          );
        },
        () => api.cancelQuery(conn.id, requestId),
      );
    },
  };
}

export const sqliteTransferMenus = {
  connection: (_conn: Connection, _host: Host): MenuEntry[] => [],
  database: (_conn: Connection, _db: string, _host: Host): MenuEntry[] => [],
  object: (conn: Connection, node: ObjectNode, host: Host): MenuEntry[] => {
    const [db, table] = node.path;
    return [
      {
        label: t("menus.export"),
        items: [
          exportAs(conn, db, table, host, "csv", "CSV…"),
          exportAs(conn, db, table, host, "json", "JSON…"),
          exportAs(conn, db, table, host, "sql", "SQL INSERTs…"),
        ],
      },
      // A view has no rows to insert into.
      ...(node.meta === "view"
        ? []
        : [
            {
              label: t("menus.importCsv"),
              disabled: conn.readOnly,
              onSelect: attempt(
                host,
                () => importCsv(conn, db, table, host),
                t("menus.importFailed"),
              ),
            },
          ]),
    ];
  },
};
