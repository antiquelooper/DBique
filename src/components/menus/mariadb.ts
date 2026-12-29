import { api } from "../../lib/api";
import type { Host, PromptField } from "../../lib/host";
import { type TextKey, t } from "../../lib/i18n";
import { confirmAction, confirmProduction } from "../../lib/protect";
import type { Connection } from "../../lib/types";
import { mysqlIdent } from "../../lib/util";
import { type EngineMenus, joinGroups } from ".";
import { attempt } from "./attempt";
import { mysqlMenus, SYSTEM_SCHEMAS } from "./mysql";

/** MariaDB right-click items: MySQL's, and what only MariaDB has. */
export const mariadbMenus: EngineMenus = {
  ...mysqlMenus,
  database: (conn, db, host) =>
    joinGroups(
      SYSTEM_SCHEMAS.includes(db.toLowerCase())
        ? []
        : [
            {
              label: t("menus.createSequence"),
              disabled: conn.readOnly,
              onSelect: attempt(
                host,
                () => createSequence(conn, db, host),
                t("menus.createSequenceFailed"),
              ),
            },
          ],
      mysqlMenus.database?.(conn, db, host) ?? [],
    ),
  object: (conn, node, host) => {
    const [db, name] = node.path;
    return joinGroups(
      node.meta === "versioned"
        ? [
            {
              label: t("menus.rowHistory"),
              onSelect: attempt(
                host,
                async () =>
                  host.runQuery(
                    conn.id,
                    await api.mariadbHistorySql(conn.id, db, name),
                    { db, title: t("menus.rowHistoryTab", { name }) },
                  ),
                t("menus.rowHistoryFailed"),
              ),
            },
            {
              label: t("menus.asOf"),
              onSelect: () => void openAsOf(conn, db, name, host),
            },
          ]
        : node.meta === "sequence"
          ? [
              {
                label: t("menus.restartSequence"),
                disabled: conn.readOnly,
                onSelect: attempt(
                  host,
                  () => restartSequence(conn, db, name, host),
                  t("menus.restartSequenceFailed"),
                ),
              },
            ]
          : [],
      mysqlMenus.object?.(conn, node, host) ?? [],
    );
  },
};

async function createSequence(conn: Connection, db: string, host: Host) {
  const number = (name: string, label: TextKey): PromptField => ({
    name,
    label: t(label),
    placeholder: t("menus.serverDefault"),
  });
  const values = await host.prompt({
    title: t("menus.createSequenceTitle", { db }),
    fields: [
      { name: "name", label: t("menus.name"), required: true },
      number("start", "menus.seqStart"),
      number("increment", "menus.seqIncrement"),
      number("minimum", "menus.seqMinimum"),
      number("maximum", "menus.seqMaximum"),
      number("cache", "menus.seqCache"),
      {
        name: "cycle",
        label: t("menus.seqCycle"),
        type: "checkbox",
        value: "false",
      },
    ],
    submitLabel: t("menus.create"),
    validate: (v) =>
      ["start", "increment", "minimum", "maximum", "cache"].every((k) =>
        /^\s*(-?\d+)?\s*$/.test(v[k]),
      )
        ? null
        : t("menus.seqNumbers"),
  });
  if (!values) return;
  const name = values.name.trim();
  const what = t("conn.write.createSequence", { name: `${db}.${name}` });
  if (!(await confirmProduction(host, conn, what))) return;
  await api.mariadbCreateSequence(conn.id, db, {
    name,
    start: values.start,
    increment: values.increment,
    minimum: values.minimum,
    maximum: values.maximum,
    cache: values.cache,
    cycle: values.cycle === "true",
  });
  host.notify(t("menus.createdSequence", { name: `${db}.${name}` }));
  host.refresh(conn.id, db);
}

async function restartSequence(
  conn: Connection,
  db: string,
  name: string,
  host: Host,
) {
  const values = await host.prompt({
    title: t("menus.restartSequenceTitle"),
    message: `${db}.${name}`,
    fields: [{ name: "next", label: t("menus.seqNext"), required: true }],
    validate: (v) =>
      /^\s*-?\d+\s*$/.test(v.next) ? null : t("menus.seqNumbers"),
  });
  if (!values) return;
  const next = values.next.trim();
  const ok = await confirmAction(host, conn, {
    title: t("menus.restartSequenceTitle"),
    message: t("menus.restartSequenceText", { name: `${db}.${name}`, next }),
    confirmLabel: t("menus.restartSequenceTitle"),
  });
  if (!ok) return;
  await api.mariadbRestartSequence(conn.id, db, name, next);
  host.notify(t("menus.restartedSequence", { name: `${db}.${name}`, next }));
}

const TIME = /^\d{4}-\d\d-\d\d( \d\d:\d\d(:\d\d(\.\d{1,6})?)?)?$/;

/** The table as it was at a time the user gives. */
async function openAsOf(
  conn: Connection,
  db: string,
  table: string,
  host: Host,
) {
  const values = await host.prompt({
    title: t("menus.asOfTitle", { name: `${db}.${table}` }),
    fields: [
      {
        name: "time",
        label: t("menus.asOfTime"),
        placeholder: "2026-01-31 09:00:00",
        required: true,
      },
    ],
    submitLabel: t("menus.asOfOpen"),
    validate: (v) => (TIME.test(v.time.trim()) ? null : t("menus.asOfInvalid")),
  });
  if (!values) return;
  const given = values.time.trim();
  // The server takes no TIMESTAMP literal without a time.
  const time = given.includes(" ") ? given : `${given} 00:00:00`;
  host.runQuery(
    conn.id,
    `SELECT * FROM ${mysqlIdent(db)}.${mysqlIdent(table)}\nFOR SYSTEM_TIME AS OF TIMESTAMP '${time}';`,
    { db, title: `${table} @ ${time}` },
  );
}
