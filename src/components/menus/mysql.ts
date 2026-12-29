import { api } from "../../lib/api";
import type { Host } from "../../lib/host";
import { locale, type TextKey, t } from "../../lib/i18n";
import { confirmAction, confirmProduction } from "../../lib/protect";
import type {
  Connection,
  ExportFormat,
  ObjectNode,
  SqlTemplate,
} from "../../lib/types";
import { formatBytes } from "../../lib/util";
import type { MenuEntry } from "../ContextMenu";
import { type EngineMenus, joinGroups } from ".";
import { attempt } from "./attempt";
import { mysqlGridMenu } from "./mysql-grid";
import { importCsv } from "./mysql-import";

/** The server's own schemas; tables cannot be created in them. */
export const SYSTEM_SCHEMAS = [
  "mysql",
  "sys",
  "information_schema",
  "performance_schema",
];

/** MySQL right-click items. */
export const mysqlMenus: EngineMenus = {
  connection: (conn, host) =>
    joinGroups(
      [
        panelEntry(conn, host, "menus.serverInfo", "mysql.server"),
        panelEntry(conn, host, "menus.processList", "mysql.processlist"),
        panelEntry(conn, host, "menus.usersGrants", "mysql.users"),
      ],
      [
        {
          label: t("menus.createDb"),
          disabled: conn.readOnly,
          onSelect: attempt(
            host,
            () => createDatabase(conn, host),
            t("menus.createDbFailed"),
          ),
        },
      ],
    ),
  database: (conn, db, host) =>
    joinGroups(
      [
        {
          label: t("menus.dbInfo"),
          onSelect: () =>
            host.openPanel({
              connId: conn.id,
              db,
              panel: "mysql.database",
              title: db,
              key: db,
            }),
        },
        ...(SYSTEM_SCHEMAS.includes(db.toLowerCase())
          ? []
          : [
              {
                label: t("menus.createTable"),
                disabled: conn.readOnly,
                onSelect: () =>
                  // One new-table tab per database: opening it again shows the form being filled in.
                  host.openPanel({
                    connId: conn.id,
                    db,
                    panel: "mysql.newTable",
                    title: { key: "panels.newTable.tab" },
                    key: db,
                  }),
              },
            ]),
      ],
      [
        {
          label: t("menus.dropDb"),
          danger: true,
          disabled: conn.readOnly,
          onSelect: attempt(
            host,
            () => dropDatabase(conn, db, host),
            t("menus.dropDbFailed"),
          ),
        },
      ],
    ),
  object: (conn, node, host) => objectMenu(conn, node, host),
  grid: mysqlGridMenu,
};

const panelEntry = (
  conn: Connection,
  host: Host,
  key: TextKey,
  panel: string,
): MenuEntry => ({
  label: t(key),
  onSelect: () => host.openPanel({ connId: conn.id, panel, title: { key } }),
});

async function createDatabase(conn: Connection, host: Host) {
  const charsets = await api.mysqlCharsets(conn.id);
  const values = await host.prompt({
    title: t("menus.createDbTitle"),
    fields: [
      { name: "name", label: t("menus.name"), required: true },
      {
        name: "charset",
        label: t("menus.charset"),
        type: "select",
        options: [
          { value: "", label: t("menus.serverDefault") },
          ...charsets.map((c) => ({
            value: c.name,
            label: `${c.name} (${c.defaultCollation})`,
          })),
        ],
      },
      {
        name: "collation",
        label: t("menus.collation"),
        type: "select",
        options: [
          { value: "", label: t("menus.charsetDefault") },
          ...charsets.flatMap((c) =>
            c.collations.map((n) => ({ value: n, label: n })),
          ),
        ],
      },
    ],
    submitLabel: t("menus.create"),
  });
  if (!values) return;
  const name = values.name.trim();
  const what = t("conn.write.createDb", { name });
  if (!(await confirmProduction(host, conn, what))) return;
  await api.mysqlCreateDatabase(
    conn.id,
    name,
    values.charset || null,
    values.collation || null,
  );
  host.notify(t("menus.createdDb", { name }));
  host.refresh(conn.id);
}

async function dropDatabase(conn: Connection, db: string, host: Host) {
  const ok = await confirmAction(host, conn, {
    title: t("menus.dropDbTitle"),
    message: t("menus.dropDbText", { db }),
    confirmLabel: t("menus.dropDbConfirm"),
    typed: db,
  });
  if (!ok) return;
  await api.mysqlDropDatabase(conn.id, db);
  host.notify(t("menus.droppedDb", { db }));
  host.refresh(conn.id);
}

function objectMenu(
  conn: Connection,
  node: ObjectNode,
  host: Host,
): MenuEntry[] {
  const [db, table] = node.path;
  const noun =
    node.meta === "view" || node.meta === "sequence" ? node.meta : "table";
  const isTable = noun === "table";
  // The server refuses to truncate a table that keeps its old rows.
  const truncates = isTable && node.meta !== "versioned";
  const nounText = t(
    noun === "view"
      ? "menus.nounView"
      : noun === "sequence"
        ? "menus.nounSequence"
        : "menus.nounTable",
  );
  const generate = (what: SqlTemplate): MenuEntry => {
    const label =
      what === "create" ? `CREATE ${noun.toUpperCase()}` : what.toUpperCase();
    return {
      label,
      onSelect: attempt(
        host,
        async () =>
          host.copy(
            await api.mysqlGenerate(conn.id, db, table, what),
            t("menus.generated", { what: label, name: `${db}.${table}` }),
          ),
        t("menus.generateFailed"),
      ),
    };
  };
  const exportAs = (format: ExportFormat, label: string): MenuEntry => ({
    label,
    onSelect: () => {
      const requestId = crypto.randomUUID();
      void host.background(
        t("menus.exportingTable", { table }),
        t("menus.exportFailed"),
        async () => {
          const r = await api.mysqlExportTable(
            conn.id,
            requestId,
            db,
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
  });

  return joinGroups(
    [
      {
        label: t("menus.tableInfo"),
        onSelect: () =>
          host.openPanel({
            connId: conn.id,
            db,
            panel: "mysql.table",
            title: table,
            // The tab id has no database in it, so name it here.
            key: `${db}.${table}`,
            props: { table },
          }),
      },
      {
        label: t("menus.generate"),
        items: [
          generate("select"),
          ...(isTable
            ? [generate("insert"), generate("update"), generate("delete")]
            : []),
          generate("create"),
        ],
      },
      {
        label: t("menus.compareWith"),
        onSelect: () => host.compareTable(conn.id, db, table),
      },
    ],
    [
      {
        label: t("menus.export"),
        items: [
          exportAs("csv", "CSV…"),
          exportAs("json", "JSON…"),
          exportAs("sql", "SQL INSERTs…"),
        ],
      },
      ...(isTable
        ? [
            {
              label: t("menus.importCsv"),
              disabled: conn.readOnly,
              onSelect: attempt(
                host,
                () => importCsv(conn, db, table, host),
                t("menus.importFailed"),
              ),
            },
          ]
        : []),
    ],
    [
      {
        label: t("menus.renameNoun", { noun: nounText }),
        disabled: conn.readOnly,
        onSelect: attempt(
          host,
          () => renameTable(conn, db, table, nounText, host),
          t("menus.renameFailed"),
        ),
      },
      ...(truncates
        ? [
            {
              label: t("menus.truncate"),
              danger: true,
              disabled: conn.readOnly,
              onSelect: attempt(
                host,
                async () => {
                  const ok = await confirmAction(host, conn, {
                    title: t("menus.truncateTitle"),
                    message: t("menus.truncateText", {
                      name: `${db}.${table}`,
                    }),
                    confirmLabel: t("menus.truncateTitle"),
                    typed: table,
                  });
                  if (!ok) return;
                  await api.mysqlTruncateTable(conn.id, db, table);
                  host.notify(t("menus.truncated", { name: `${db}.${table}` }));
                },
                t("menus.truncateFailed"),
              ),
            },
          ]
        : []),
      {
        label: t("menus.dropNoun", { noun: nounText }),
        danger: true,
        disabled: conn.readOnly,
        onSelect: attempt(
          host,
          async () => {
            const ok = await confirmAction(host, conn, {
              title: t("menus.dropNounTitle", { noun: nounText }),
              message: t(
                noun === "view"
                  ? "menus.dropViewText"
                  : noun === "sequence"
                    ? "menus.dropSequenceText"
                    : "menus.dropTableText",
                { name: `${db}.${table}` },
              ),
              confirmLabel: t("menus.dropNounTitle", { noun: nounText }),
              typed: table,
            });
            if (!ok) return;
            await api.mysqlDropTable(conn.id, db, table);
            host.notify(
              t("menus.droppedNoun", {
                noun: nounText,
                name: `${db}.${table}`,
              }),
            );
            host.refresh(conn.id, db);
          },
          t("menus.dropFailed"),
        ),
      },
    ],
  );
}

async function renameTable(
  conn: Connection,
  db: string,
  table: string,
  noun: string,
  host: Host,
) {
  const values = await host.prompt({
    title: t("menus.renameTitle", { noun }),
    message: `${db}.${table}`,
    fields: [
      { name: "name", label: t("menus.newName"), value: table, required: true },
    ],
    submitLabel: t("menus.rename"),
  });
  const name = values?.name.trim();
  if (!name || name === table) return;
  const ok = await confirmAction(host, conn, {
    title: t("menus.renameTitle", { noun }),
    message: t("menus.renameText", { from: table, to: name }),
    confirmLabel: t("menus.rename"),
    danger: false,
  });
  if (!ok) return;
  await api.mysqlRenameTable(conn.id, db, table, name);
  host.notify(t("menus.renamed", { from: table, to: name }));
  host.refresh(conn.id, db);
}
