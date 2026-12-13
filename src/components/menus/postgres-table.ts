import { api } from "../../lib/api";
import type { Host } from "../../lib/host";
import { locale, type TextKey, t } from "../../lib/i18n";
import { confirmAction } from "../../lib/protect";
import type { Connection, ObjectNode, SqlTemplate } from "../../lib/types";
import type { MenuEntry } from "../ContextMenu";
import { joinGroups } from ".";
import { attempt } from "./attempt";

interface Words {
  noun: TextKey;
  /** What CREATE of it is called. */
  create: string;
  /** The drop confirmation. */
  drop: TextKey;
}

const TABLE_WORDS: Words = {
  noun: "menus.nounTable",
  create: "TABLE",
  drop: "menus.dropTableText",
};

/** By `ObjectNode.meta`; a node without one is a table. */
const WORDS: Record<string, Words> = {
  view: {
    noun: "menus.nounView",
    create: "VIEW",
    drop: "menus.dropViewText",
  },
  matview: {
    noun: "pgtable.nounMatview",
    create: "MATERIALIZED VIEW",
    drop: "pgtable.dropMatviewText",
  },
  foreign: {
    noun: "pgtable.nounForeign",
    create: "FOREIGN TABLE",
    drop: "pgtable.dropForeignText",
  },
};

/** PostgreSQL table, view, materialized view and foreign table items. */
export const pgTableMenus = {
  connection: (): MenuEntry[] => [],
  database: (): MenuEntry[] => [],
  schema: (): MenuEntry[] => [],
  object: (conn: Connection, node: ObjectNode, host: Host): MenuEntry[] =>
    objectMenu(conn, node, host),
};

function objectMenu(
  conn: Connection,
  node: ObjectNode,
  host: Host,
): MenuEntry[] {
  const [db, schema, name] = node.path;
  const matview = node.meta === "matview";
  // Only a plain table takes row templates and Truncate; the others are read, or depend on a
  // server (foreign tables) we cannot ask what it accepts.
  const plain = !node.meta;
  const words = WORDS[node.meta ?? ""] ?? TABLE_WORDS;
  const full = `${schema}.${name}`;
  const noun = t(words.noun);
  const generate = (what: SqlTemplate): MenuEntry => {
    const label =
      what === "create" ? `CREATE ${words.create}` : what.toUpperCase();
    return {
      label,
      onSelect: attempt(
        host,
        async () =>
          // Into an editor, never run: the user reads and fills it in first.
          host.putQuery(
            conn.id,
            await api.postgresGenerate(conn.id, db, schema, name, what),
            db,
          ),
        t("menus.generateFailed"),
      ),
    };
  };

  return joinGroups(
    [
      {
        label: t("menus.tableInfo"),
        onSelect: () =>
          host.openPanel({
            connId: conn.id,
            db,
            panel: "postgres.table",
            title: name,
            // The tab id has no database or schema in it, so name them here.
            key: `${db}.${schema}.${name}`,
            props: { schema, table: name },
          }),
      },
      {
        label: t("menus.generate"),
        items: [
          generate("select"),
          ...(plain
            ? [generate("insert"), generate("update"), generate("delete")]
            : []),
          generate("create"),
        ],
      },
    ],
    [
      {
        label: t("pgtable.countRows"),
        onSelect: () =>
          void host.background(
            t("pgtable.counting", { name: full }),
            t("pgtable.countFailed"),
            async () =>
              t("pgtable.counted", {
                name: full,
                n: (
                  await api.postgresCountRows(conn.id, db, schema, name)
                ).toLocaleString(locale()),
              }),
          ),
      },
      ...(matview
        ? [
            {
              label: t("pgtable.refresh"),
              disabled: conn.readOnly,
              onSelect: attempt(
                host,
                () => refreshMatview(conn, db, schema, name, host),
                t("pgtable.refreshFailed"),
              ),
            },
          ]
        : []),
    ],
    [
      {
        label: t("menus.renameNoun", { noun }),
        disabled: conn.readOnly,
        onSelect: attempt(
          host,
          () => renameTable(conn, db, schema, name, noun, host),
          t("menus.renameFailed"),
        ),
      },
      ...(plain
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
                    message: t("menus.truncateText", { name: full }),
                    confirmLabel: t("menus.truncateTitle"),
                    typed: name,
                  });
                  if (!ok) return;
                  await api.postgresTruncateTable(conn.id, db, schema, name);
                  host.notify(t("menus.truncated", { name: full }));
                },
                t("menus.truncateFailed"),
              ),
            },
          ]
        : []),
      {
        label: t("menus.dropNoun", { noun }),
        danger: true,
        disabled: conn.readOnly,
        onSelect: attempt(
          host,
          async () => {
            const ok = await confirmAction(host, conn, {
              title: t("menus.dropNounTitle", { noun }),
              message: t(words.drop, { name: full }),
              confirmLabel: t("menus.dropNounTitle", { noun }),
              typed: name,
            });
            if (!ok) return;
            await api.postgresDropTable(conn.id, db, schema, name);
            host.notify(t("menus.droppedNoun", { noun, name: full }));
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
  schema: string,
  table: string,
  noun: string,
  host: Host,
) {
  const values = await host.prompt({
    title: t("menus.renameTitle", { noun }),
    message: `${schema}.${table}`,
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
  await api.postgresRenameTable(conn.id, db, schema, table, name);
  host.notify(t("menus.renamed", { from: table, to: name }));
  host.refresh(conn.id, db);
}

async function refreshMatview(
  conn: Connection,
  db: string,
  schema: string,
  name: string,
  host: Host,
) {
  const full = `${schema}.${name}`;
  const ok = await confirmAction(host, conn, {
    title: t("pgtable.refreshTitle"),
    message: t("pgtable.refreshText", { name: full }),
    confirmLabel: t("pgtable.refreshConfirm"),
    danger: false,
  });
  if (!ok) return;
  const requestId = crypto.randomUUID();
  await host.background(
    t("pgtable.refreshing", { name: full }),
    t("pgtable.refreshFailed"),
    async () => {
      await api.postgresRefreshMatview(conn.id, requestId, db, schema, name);
      return t("pgtable.refreshed", { name: full });
    },
    () => api.cancelQuery(conn.id, requestId),
  );
}
