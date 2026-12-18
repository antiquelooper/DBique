import { api } from "../../lib/api";
import type { Host } from "../../lib/host";
import { locale, t } from "../../lib/i18n";
import { confirmAction } from "../../lib/protect";
import type { Connection, ObjectNode, SqlTemplate } from "../../lib/types";
import type { MenuEntry } from "../ContextMenu";
import { joinGroups } from ".";
import { attempt } from "./attempt";

/** SQLite table and view items. */
export const sqliteTableMenus = {
  connection: (_conn: Connection, _host: Host): MenuEntry[] => [],
  database: (_conn: Connection, _db: string, _host: Host): MenuEntry[] => [],
  object: (conn: Connection, node: ObjectNode, host: Host): MenuEntry[] =>
    objectMenu(conn, node, host),
};

function objectMenu(
  conn: Connection,
  node: ObjectNode,
  host: Host,
): MenuEntry[] {
  const [db, name] = node.path;
  const view = node.meta === "view";
  const noun = t(view ? "menus.nounView" : "menus.nounTable");
  const generate = (what: SqlTemplate): MenuEntry => ({
    label:
      what === "create"
        ? `CREATE ${view ? "VIEW" : "TABLE"}`
        : what.toUpperCase(),
    onSelect: attempt(
      host,
      async () =>
        // Into an editor, never run: the user reads and fills it in first.
        host.putQuery(
          conn.id,
          await api.sqliteGenerate(conn.id, db, name, what),
          db,
        ),
      t("menus.generateFailed"),
    ),
  });

  return joinGroups(
    [
      {
        label: t("menus.tableInfo"),
        onSelect: () =>
          host.openPanel({
            connId: conn.id,
            db,
            panel: "sqlite.table",
            // An attached database's table may share a name with one of `main`.
            title: db === "main" ? name : `${db}.${name}`,
            key: db === "main" ? name : `${db}.${name}`,
            props: { table: name },
          }),
      },
      {
        label: t("menus.generate"),
        items: [
          generate("select"),
          ...(view
            ? []
            : [generate("insert"), generate("update"), generate("delete")]),
          generate("create"),
        ],
      },
    ],
    [
      {
        label: t("sqlitetable.countRows"),
        onSelect: () =>
          void host.background(
            t("sqlitetable.counting", { name }),
            t("sqlitetable.countFailed"),
            async () =>
              t("sqlitetable.counted", {
                name,
                n: (
                  await api.sqliteCountRows(conn.id, db, name)
                ).toLocaleString(locale()),
              }),
          ),
      },
    ],
    [
      // SQLite cannot rename a view, and a view has no rows of its own to delete.
      ...(view
        ? []
        : [
            {
              label: t("menus.renameNoun", { noun }),
              disabled: conn.readOnly,
              onSelect: attempt(
                host,
                () => renameTable(conn, db, name, noun, host),
                t("menus.renameFailed"),
              ),
            },
            {
              label: t("sqlitetable.empty"),
              danger: true,
              disabled: conn.readOnly,
              onSelect: attempt(
                host,
                async () => {
                  const ok = await confirmAction(host, conn, {
                    title: t("sqlitetable.emptyTitle"),
                    message: t("sqlitetable.emptyText", { name }),
                    confirmLabel: t("sqlitetable.emptyTitle"),
                    typed: name,
                  });
                  if (!ok) return;
                  await api.sqliteEmptyTable(conn.id, db, name);
                  host.notify(t("sqlitetable.emptied", { name }));
                },
                t("sqlitetable.emptyFailed"),
              ),
            },
          ]),
      {
        label: t("menus.dropNoun", { noun }),
        danger: true,
        disabled: conn.readOnly,
        onSelect: attempt(
          host,
          async () => {
            const ok = await confirmAction(host, conn, {
              title: t("menus.dropNounTitle", { noun }),
              message: t(view ? "menus.dropViewText" : "menus.dropTableText", {
                name,
              }),
              confirmLabel: t("menus.dropNounTitle", { noun }),
              typed: name,
            });
            if (!ok) return;
            await api.sqliteDropTable(conn.id, db, name);
            host.notify(t("menus.droppedNoun", { noun, name }));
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
    message: table,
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
  await api.sqliteRenameTable(conn.id, db, table, name);
  host.notify(t("menus.renamed", { from: table, to: name }));
  host.refresh(conn.id, db);
}
