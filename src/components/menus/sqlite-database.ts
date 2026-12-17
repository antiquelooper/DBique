import { api } from "../../lib/api";
import type { Host } from "../../lib/host";
import { type TextKey, t } from "../../lib/i18n";
import { confirmAction } from "../../lib/protect";
import type { Connection, ObjectNode } from "../../lib/types";
import { formatBytes } from "../../lib/util";
import type { MenuEntry } from "../ContextMenu";
import { joinGroups } from ".";
import { attempt } from "./attempt";

interface Task {
  run: (id: string, requestId: string) => Promise<void>;
  label: TextKey;
  title: TextKey;
  text: TextKey;
  busy: TextKey;
  done: TextKey;
  failed: TextKey;
}

/** The writes that rebuild or analyze the file; each asks first. */
const VACUUM: Task = {
  run: (id, requestId) => api.sqliteVacuum(id, requestId),
  label: "sqlitedb.vacuum",
  title: "sqlitedb.vacuumTitle",
  text: "sqlitedb.vacuumText",
  busy: "sqlitedb.vacuuming",
  done: "sqlitedb.vacuumed",
  failed: "sqlitedb.vacuumFailed",
};

const OPTIMIZE: Task = {
  run: (id, requestId) => api.sqliteOptimize(id, requestId),
  label: "sqlitedb.optimize",
  title: "sqlitedb.optimizeTitle",
  text: "sqlitedb.optimizeText",
  busy: "sqlitedb.optimizing",
  done: "sqlitedb.optimized",
  failed: "sqlitedb.optimizeFailed",
};

/** SQLite database items, on the `main` row: info, create table, integrity check, backup, vacuum, optimize. */
export const sqliteDatabaseMenus = {
  connection: (_conn: Connection, _host: Host): MenuEntry[] => [],
  database: (conn: Connection, db: string, host: Host): MenuEntry[] =>
    joinGroups(
      [
        {
          label: t("menus.dbInfo"),
          onSelect: () =>
            host.openPanel({
              connId: conn.id,
              db,
              panel: "sqlite.database",
              // Every SQLite connection's database is `main`: name the connection instead.
              title: { key: "sqlitedb.infoTab", params: { conn: conn.name } },
            }),
        },
        {
          label: t("menus.createTable"),
          disabled: conn.readOnly,
          onSelect: () =>
            // One new-table tab per database: opening it again shows the form being filled in.
            host.openPanel({
              connId: conn.id,
              db,
              panel: "sqlite.newTable",
              title: { key: "panels.newTable.tab" },
              key: db,
            }),
        },
        {
          label: t("sqlitedb.integrityCheck"),
          onSelect: () => integrityCheck(conn, host),
        },
      ],
      [{ label: t("sqlitedb.backup"), onSelect: () => backup(conn, host) }],
      [VACUUM, OPTIMIZE].map((task) => ({
        label: t(task.label),
        disabled: conn.readOnly,
        onSelect: attempt(
          host,
          () => maintain(conn, host, task),
          t(task.failed, { name: conn.name }),
        ),
      })),
    ),
  object: (
    _conn: Connection,
    _node: ObjectNode,
    _host: Host,
  ): MenuEntry[] => [],
};

function integrityCheck(conn: Connection, host: Host) {
  const name = conn.name;
  const requestId = crypto.randomUUID();
  void host.background(
    t("sqlitedb.checking", { name }),
    t("sqlitedb.checkFailed", { name }),
    async () => {
      const rows = await api.sqliteIntegrityCheck(conn.id, requestId);
      if (rows.length === 1 && rows[0] === "ok") {
        return t("sqlitedb.checkOk", { name });
      }
      // The problems as SQLite words them, in an error notice that stays until dismissed.
      throw new Error(rows.join("\n"));
    },
    () => api.cancelQuery(conn.id, requestId),
  );
}

function backup(conn: Connection, host: Host) {
  const name = conn.name;
  const requestId = crypto.randomUUID();
  void host.background(
    t("sqlitedb.backingUp", { name }),
    t("sqlitedb.backupFailed", { name }),
    async () => {
      const r = await api.sqliteBackup(conn.id, requestId);
      return (
        r &&
        t("sqlitedb.backedUp", {
          name,
          size: formatBytes(r.bytes),
          path: r.path,
        })
      );
    },
    () => api.cancelQuery(conn.id, requestId),
  );
}

async function maintain(conn: Connection, host: Host, task: Task) {
  const name = conn.name;
  const ok = await confirmAction(host, conn, {
    title: t(task.title),
    message: t(task.text, { name }),
    confirmLabel: t(task.title),
    danger: false,
  });
  if (!ok) return;
  const requestId = crypto.randomUUID();
  await host.background(
    t(task.busy, { name }),
    t(task.failed, { name }),
    async () => {
      await task.run(conn.id, requestId);
      return t(task.done, { name });
    },
    () => api.cancelQuery(conn.id, requestId),
  );
}
