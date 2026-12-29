import { api } from "../../lib/api";
import type { Host, PromptField } from "../../lib/host";
import { locale, type TextKey, t } from "../../lib/i18n";
import { confirmAction } from "../../lib/protect";
import type { Connection } from "../../lib/types";
import { engineOf } from "../../lib/util";
import { matchColumn } from "./importMapping";

/** What a delimiter looks like in a sentence. */
const DELIMITER_NAME: Record<string, TextKey> = {
  ",": "menus.delimComma",
  ";": "menus.delimSemicolon",
  "\t": "menus.delimTab",
  "|": "menus.delimPipe",
};

/**
 * Import CSV…: the backend opens the file dialog and reads the head of the file,
 * the user maps its columns and confirms, then the backend inserts in one transaction.
 * `schema` is PostgreSQL's: it names the table (`schema.table`) and picks that engine's commands.
 * A SQLite connection picks its own; its `db` is `main` or an attached database.
 */
export async function importCsv(
  conn: Connection,
  db: string,
  table: string,
  host: Host,
  schema?: string,
) {
  const sqlite = conn.kind === "sqlite";
  const pick = sqlite
    ? await api.sqliteImportPick(conn.id, db, table)
    : schema === undefined
      ? await api.mysqlImportPick(conn.id, db, table)
      : await api.postgresImportPick(conn.id, db, schema, table);
  if (!pick) return;
  const name = `${schema ?? db}.${table}`;
  const names = pick.columns.map((c) => c.name);
  // Header names that match table columns map by name; with no match at all, by position.
  const named = pick.header.some((h) => matchColumn(names, h) !== undefined);
  const defaultFor = (i: number) =>
    named
      ? (matchColumn(names, pick.header[i] ?? null) ?? "")
      : (names[i] ?? "");

  const fields: PromptField[] = [
    {
      name: "hasHeader",
      label: t("menus.importHeader"),
      type: "checkbox",
      value: "true",
    },
    {
      name: "emptyAsNull",
      label: t("menus.importEmptyNull"),
      type: "checkbox",
      value: "true",
    },
    ...pick.header.map(
      (h, i): PromptField => ({
        name: `col${i}`,
        label: h ? `${i + 1}. ${h}` : t("menus.importColumn", { n: i + 1 }),
        type: "select",
        value: defaultFor(i),
        options: [
          { value: "", label: t("menus.importSkip") },
          ...pick.columns.map((c) => ({
            value: c.name,
            // A SQLite column may declare no type.
            label: c.columnType ? `${c.name} (${c.columnType})` : c.name,
          })),
        ],
      }),
    ),
  ];
  const mappingOf = (v: Record<string, string>) =>
    pick.header.map((_, i) => v[`col${i}`] || null);
  const sample = pick.sample[0];
  const delimiter = DELIMITER_NAME[pick.delimiter];
  const values = await host.prompt({
    title: t("menus.importTitle", { table }),
    message: [
      t("menus.importMessage", {
        file: pick.fileName,
        n: pick.header.length,
        delimiter: delimiter ? t(delimiter) : pick.delimiter,
      }),
      sample &&
        t("menus.importSample", {
          row: sample.map((v) => v ?? "NULL").join(" | "),
        }),
    ]
      .filter(Boolean)
      .join(" "),
    fields,
    submitLabel: t("menus.next"),
    // Inline, so the mapping can be fixed without picking the file again.
    validate: (v) => {
      const targets = mappingOf(v).filter((m) => m !== null);
      if (targets.length === 0) return t("menus.importMapOne");
      if (new Set(targets).size !== targets.length)
        return t("menus.importMapTwice");
      return null;
    },
  });
  if (!values) return;
  const mapping = mappingOf(values);

  const ok = await confirmAction(host, conn, {
    title: t("menus.importConfirmTitle"),
    // MySQL's text adds that a non-InnoDB table cannot roll back.
    message: t(
      engineOf(conn.kind) === "mysql"
        ? "menus.importConfirmText"
        : "pgtransfer.importConfirmText",
      { file: pick.fileName, name },
    ),
    confirmLabel: t("menus.importConfirm"),
    danger: false,
  });
  if (!ok) return;
  const requestId = crypto.randomUUID();
  await host.background(
    t("menus.importing", { file: pick.fileName }),
    t("menus.importFailed"),
    async () => {
      const options = {
        delimiter: pick.delimiter,
        hasHeader: values.hasHeader === "true",
        mapping,
        emptyAsNull: values.emptyAsNull === "true",
      };
      const report = sqlite
        ? await api.sqliteImportRun(
            conn.id,
            requestId,
            db,
            table,
            pick.token,
            options,
          )
        : schema === undefined
          ? await api.mysqlImportRun(
              conn.id,
              requestId,
              db,
              table,
              pick.token,
              options,
            )
          : await api.postgresImportRun(
              conn.id,
              requestId,
              db,
              schema,
              table,
              pick.token,
              options,
            );
      return t("menus.imported", {
        n: report.rows.toLocaleString(locale()),
        table,
        ms: report.elapsedMs,
      });
    },
    () => api.cancelQuery(conn.id, requestId),
  );
}
