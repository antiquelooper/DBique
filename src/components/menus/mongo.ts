import type { Host } from "../../lib/host";
import type { TextKey } from "../../lib/i18n";
import { t } from "../../lib/i18n";
import type { Connection } from "../../lib/types";
import type { MenuEntry } from "../ContextMenu";
import type { EngineMenus } from ".";
import * as act from "./mongoActions";
import { type TemplateKind, templateQuery } from "./mongoQuery";

/** Databases MongoDB itself owns; they cannot be dropped from here. */
const SYSTEM_DATABASES = ["admin", "local", "config"];

const TEMPLATES: [TemplateKind, TextKey][] = [
  ["find", "mongo.menu.gFind"],
  ["aggregate", "mongo.menu.gAggregate"],
  ["insertOne", "mongo.menu.gInsert"],
  ["updateMany", "mongo.menu.gUpdate"],
  ["deleteMany", "mongo.menu.gDelete"],
];

/** MongoDB right-click items. */
export const mongoMenus: EngineMenus = {
  connection: (conn, host) => [
    {
      label: t("mongo.menu.serverStatus"),
      onSelect: () => act.openServerPanel(conn, host, "server"),
    },
    {
      label: t("mongo.menu.currentOps"),
      onSelect: () => act.openServerPanel(conn, host, "currentOp"),
    },
    {
      label: t("mongo.menu.users"),
      onSelect: () => act.openServerPanel(conn, host, "users"),
    },
    "separator",
    {
      label: t("mongo.menu.createDatabase"),
      onSelect: act.attempt(host, () => act.createDatabase(conn, host)),
    },
  ],

  database: (conn, db, host) => [
    {
      label: t("mongo.menu.createCollection"),
      onSelect: act.attempt(host, () => act.createCollection(conn, db, host)),
    },
    {
      label: t("mongo.menu.dbStats"),
      onSelect: () => act.openStats(conn, db, host),
    },
    "separator",
    {
      label: t("mongo.menu.exportDb"),
      onSelect: act.attempt(host, () => act.exportDatabase(conn, db, host)),
    },
    {
      label: t("mongo.menu.importJson"),
      onSelect: act.attempt(host, () => act.importIntoDatabase(conn, db, host)),
    },
    "separator",
    {
      label: t("mongo.menu.dropDb"),
      danger: true,
      disabled: SYSTEM_DATABASES.includes(db),
      onSelect: act.attempt(host, () => act.dropDatabase(conn, db, host)),
    },
  ],

  object: (conn, node, host) => {
    const db = node.path[0];
    const name = node.name;
    return collectionMenu(conn, db, name, host);
  },
};

function collectionMenu(
  conn: Connection,
  db: string,
  name: string,
  host: Host,
): MenuEntry[] {
  return [
    {
      label: t("mongo.menu.collInfo"),
      onSelect: () => act.openCollectionPanel(conn, db, name, host),
    },
    {
      label: t("mongo.menu.generate"),
      // Copied, not opened: the menu is for grabbing a skeleton to paste into a query tab.
      items: TEMPLATES.map(([kind, label]) => ({
        label: t(label),
        onSelect: () =>
          host.copy(
            templateQuery(kind, name),
            t("mongo.menu.copiedTemplate", { kind: t(label), name }),
          ),
      })),
    },
    "separator",
    {
      label: t("mongo.menu.export"),
      items: [
        {
          label: t("mongo.menu.exportJson"),
          onSelect: () => act.exportCollection(conn, db, name, "json", host),
        },
        {
          label: t("mongo.menu.exportJsonl"),
          onSelect: () => act.exportCollection(conn, db, name, "jsonl", host),
        },
        {
          label: t("mongo.menu.exportCsv"),
          onSelect: () => act.exportCollection(conn, db, name, "csv", host),
        },
      ],
    },
    {
      label: t("mongo.menu.import"),
      items: [
        {
          label: t("mongo.menu.importJsonFile"),
          onSelect: act.attempt(host, () =>
            act.importIntoCollection(conn, db, name, "json", host),
          ),
        },
        {
          label: t("mongo.menu.importCsv"),
          onSelect: act.attempt(host, () =>
            act.importIntoCollection(conn, db, name, "csv", host),
          ),
        },
      ],
    },
    {
      label: t("mongo.menu.rename"),
      onSelect: act.attempt(host, () =>
        act.renameCollection(conn, db, name, host),
      ),
    },
    {
      label: t("mongo.menu.duplicate"),
      onSelect: act.attempt(host, () =>
        act.duplicateCollection(conn, db, name, host),
      ),
    },
    "separator",
    {
      label: t("mongo.menu.empty"),
      danger: true,
      onSelect: act.attempt(host, () =>
        act.emptyCollection(conn, db, name, host),
      ),
    },
    {
      label: t("mongo.menu.drop"),
      danger: true,
      onSelect: act.attempt(host, () =>
        act.dropCollection(conn, db, name, host),
      ),
    },
  ];
}
