import { api } from "../../lib/api";
import type { Host, PromptField } from "../../lib/host";
import { locale, type TextKey, t } from "../../lib/i18n";
import { confirmAction } from "../../lib/protect";
import type { Connection } from "../../lib/types";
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
 */
export async function importCsv(
  conn: Connection,
  db: string,
  table: string,
  host: Host,
) {
  const pick = await api.mysqlImportPick(conn.id, db, table);
  if (!pick) return;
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
            label: `${c.name} (${c.columnType})`,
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
    message: t("menus.importConfirmText", {
      file: pick.fileName,
      name: `${db}.${table}`,
    }),
    confirmLabel: t("menus.importConfirm"),
    danger: false,
  });
  if (!ok) return;
  const requestId = crypto.randomUUID();
  await host.background(
    t("menus.importing", { file: pick.fileName }),
    t("menus.importFailed"),
    async () => {
      const report = await api.mysqlImportRun(
        conn.id,
        requestId,
        db,
        table,
        pick.token,
        {
          delimiter: pick.delimiter,
          hasHeader: values.hasHeader === "true",
          mapping,
          emptyAsNull: values.emptyAsNull === "true",
        },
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
