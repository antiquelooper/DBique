import { api } from "../../lib/api";
import type { Editing } from "../../lib/editing";
import type { Host } from "../../lib/host";
import { locale, type TextKey, t } from "../../lib/i18n";
import { confirmAction, confirmProduction } from "../../lib/protect";
import type {
  Connection,
  MongoExportFormat,
  MongoImportFormat,
  MongoImportReport,
} from "../../lib/types";
import { formatBytes, formatMs, toAppError } from "../../lib/util";
import { effective, keepTypes, sameJson, setDocument } from "../editing/mongo";
import { idOf, relaxed } from "./mongoQuery";

// The prompt/confirm/run flows behind the MongoDB menus. Each reports its own failures through
// `attempt`; destructive ones ask first, and the ones that drop or empty something make the user
// type the name.

const MB = 1024 * 1024;

/** A menu handler that shows a failure as a notice instead of leaving a rejected promise. */
export const attempt = (host: Host, work: () => Promise<void>) => () => {
  work().catch((e) => host.notify(toAppError(e).message, "error"));
};

/** A positive number from a prompt field; null when left blank. */
function positive(text: string, bad: TextKey): number | null {
  const value = text.trim();
  if (!value) return null;
  const n = Number(value);
  if (!Number.isFinite(n) || n <= 0) {
    throw new Error(t(bad));
  }
  return n;
}

// ---- Connection ----

export async function createDatabase(conn: Connection, host: Host) {
  const v = await host.prompt({
    title: t("mgmenu.createDbTitle"),
    message: t("mgmenu.createDbText"),
    fields: [
      { name: "db", label: t("menus.fieldDatabase"), required: true },
      {
        name: "collection",
        label: t("mgmenu.firstCollection"),
        required: true,
      },
    ],
    submitLabel: t("menus.create"),
  });
  if (!v) return;
  const db = v.db.trim();
  const collection = v.collection.trim();
  const what = t("conn.write.createDb", { name: db });
  if (!(await confirmProduction(host, conn, what))) return;
  await api.mongoCreateDatabase(conn.id, db, collection);
  host.refresh(conn.id);
  host.notify(t("mgmenu.created", { name: `${db}.${collection}` }));
}

export function openServerPanel(
  conn: Connection,
  host: Host,
  panel: "server" | "currentOp" | "users",
) {
  const key: TextKey = {
    server: "mongo.menu.serverStatus" as const,
    currentOp: "mongo.menu.currentOps" as const,
    users: "mongo.menu.users" as const,
  }[panel];
  host.openPanel({
    connId: conn.id,
    db: panel === "users" ? (conn.database ?? undefined) : undefined,
    panel: `mongo.${panel}`,
    title: { key },
    key: panel,
  });
}

// ---- Database ----

export async function createCollection(
  conn: Connection,
  db: string,
  host: Host,
) {
  const v = await host.prompt({
    title: t("mgmenu.createCollTitle"),
    message: t("mgmenu.inDb", { db }),
    fields: [
      { name: "name", label: t("menus.name"), required: true },
      {
        name: "size",
        label: t("mgmenu.cappedSize"),
        type: "number",
        placeholder: t("mgmenu.cappedHint"),
      },
      {
        name: "max",
        label: t("mgmenu.maxDocs"),
        type: "number",
        placeholder: t("mgmenu.maxHint"),
      },
      {
        name: "validator",
        label: t("mgmenu.validatorJson"),
        type: "textarea",
        placeholder:
          '{"$jsonSchema": {"bsonType": "object", "required": ["name"]}}',
      },
    ],
    submitLabel: t("menus.create"),
  });
  if (!v) return;
  const size = positive(v.size, "mgmenu.cappedBad");
  const max = positive(v.max, "mgmenu.maxBad");
  const name = v.name.trim();
  const what = t("conn.write.createCollection", { name: `${db}.${name}` });
  if (!(await confirmProduction(host, conn, what))) return;
  await api.mongoCreateCollection(conn.id, db, name, {
    cappedSize: size === null ? null : Math.round(size * MB),
    cappedMax: max === null ? null : Math.round(max),
    validator: v.validator.trim() || null,
  });
  host.refresh(conn.id, db);
  host.notify(t("mgmenu.createdColl", { name: `${db}.${name}` }));
}

export function openStats(conn: Connection, db: string, host: Host) {
  host.openPanel({
    connId: conn.id,
    db,
    panel: "mongo.stats",
    title: { key: "mongo.stats.tabTitle", params: { db } },
    key: `stats:${db}`,
  });
}

export async function dropDatabase(conn: Connection, db: string, host: Host) {
  const ok = await confirmAction(host, conn, {
    title: t("menus.dropDbTitle"),
    message: t("mgmenu.dropDbText", { db }),
    confirmLabel: t("menus.dropDbConfirm"),
    typed: db,
  });
  if (!ok) return;
  await api.mongoDropDatabase(conn.id, db);
  host.refresh(conn.id);
  host.notify(t("menus.droppedDb", { db }));
}

export function exportDatabase(conn: Connection, db: string, host: Host) {
  const requestId = crypto.randomUUID();
  return host.background(
    t("menus.exporting", { name: db }),
    t("menus.exportFailed"),
    async () => {
      const r = await api.mongoExportDatabase(conn.id, requestId, db);
      return r && exportText(r.collections, r.documents, r.bytes, r.path);
    },
    () => api.cancelQuery(conn.id, requestId),
  );
}

function exportText(
  collections: number,
  documents: number,
  bytes: number,
  path: string,
) {
  const n = documents.toLocaleString(locale());
  const size = formatBytes(bytes);
  return collections === 1
    ? t("mgmenu.exportedOne", { n, size, path })
    : t("mgmenu.exportedMany", {
        c: collections.toLocaleString(locale()),
        n,
        size,
        path,
      });
}

function importText(db: string, collection: string, r: MongoImportReport) {
  const name = `${db}.${collection}`;
  const n = r.inserted.toLocaleString(locale());
  const time = formatMs(r.elapsedMs);
  return r.skipped > 0
    ? t("mgmenu.importedSkipped", {
        n,
        name,
        skipped: r.skipped.toLocaleString(locale()),
        error: r.firstError ?? t("mgmenu.refused"),
        time,
      })
    : t("mgmenu.imported", { n, name, time });
}

function runImport(
  conn: Connection,
  db: string,
  collection: string,
  format: MongoImportFormat,
  host: Host,
) {
  const requestId = crypto.randomUUID();
  return host.background(
    t("mgmenu.importing", { name: `${db}.${collection}` }),
    t("menus.importFailed"),
    async () => {
      const r = await api.mongoImport(
        conn.id,
        requestId,
        db,
        collection,
        format,
      );
      if (!r) return null;
      host.refresh(conn.id, db);
      return importText(db, collection, r);
    },
    () => api.cancelQuery(conn.id, requestId),
  );
}

/** Database menu: pick the target collection (new or existing), then the file. */
export async function importIntoDatabase(
  conn: Connection,
  db: string,
  host: Host,
) {
  const v = await host.prompt({
    title: t("mgmenu.importJsonTitle"),
    message: t("mgmenu.importJsonText"),
    fields: [
      { name: "collection", label: t("mgmenu.collection"), required: true },
    ],
    submitLabel: t("menus.chooseFile"),
  });
  if (!v) return;
  const collection = v.collection.trim();
  const what = t("conn.write.importDocs", { name: `${db}.${collection}` });
  if (!(await confirmProduction(host, conn, what))) return;
  await runImport(conn, db, collection, "json", host);
}

// ---- Collection ----

export function openCollectionPanel(
  conn: Connection,
  db: string,
  collection: string,
  host: Host,
) {
  host.openPanel({
    connId: conn.id,
    db,
    panel: "mongo.collection",
    title: { key: "mongo.coll.tabTitle", params: { name: collection } },
    key: `${db}.${collection}`,
    props: { collection },
  });
}

export function exportCollection(
  conn: Connection,
  db: string,
  collection: string,
  format: MongoExportFormat,
  host: Host,
) {
  const requestId = crypto.randomUUID();
  return host.background(
    t("menus.exporting", { name: `${db}.${collection}` }),
    t("menus.exportFailed"),
    async () => {
      const r = await api.mongoExportCollection(
        conn.id,
        requestId,
        db,
        collection,
        format,
      );
      return r && exportText(r.collections, r.documents, r.bytes, r.path);
    },
    () => api.cancelQuery(conn.id, requestId),
  );
}

export async function importIntoCollection(
  conn: Connection,
  db: string,
  collection: string,
  format: MongoImportFormat,
  host: Host,
) {
  const ok = await confirmAction(host, conn, {
    title: t("mgmenu.importDocsTitle"),
    message: t(
      format === "csv" ? "mgmenu.importCsvText" : "mgmenu.importJsonFileText",
      { name: `${db}.${collection}` },
    ),
    confirmLabel: t("menus.chooseFile"),
    danger: false,
  });
  if (!ok) return;
  await runImport(conn, db, collection, format, host);
}

export async function renameCollection(
  conn: Connection,
  db: string,
  collection: string,
  host: Host,
) {
  const v = await host.prompt({
    title: t("mgmenu.renameTitle"),
    fields: [
      {
        name: "to",
        label: t("menus.newName"),
        value: collection,
        required: true,
      },
    ],
    submitLabel: t("mgmenu.renameSubmit"),
  });
  const to = v?.to.trim();
  if (!to || to === collection) return;
  const ok = await confirmAction(host, conn, {
    title: t("mgmenu.renameTitle"),
    message: t("mgmenu.renameText", { from: `${db}.${collection}`, to }),
    confirmLabel: t("menus.rename"),
  });
  if (!ok) return;
  await api.mongoRenameCollection(conn.id, db, collection, to);
  host.refresh(conn.id, db);
  host.notify(t("menus.renamed", { from: collection, to }));
}

export async function duplicateCollection(
  conn: Connection,
  db: string,
  collection: string,
  host: Host,
) {
  const v = await host.prompt({
    title: t("mgmenu.dupTitle"),
    message: t("mgmenu.dupText"),
    fields: [
      {
        name: "to",
        label: t("mgmenu.newCollection"),
        value: `${collection}_copy`,
        required: true,
      },
    ],
    submitLabel: t("mgmenu.dupSubmit"),
  });
  const to = v?.to.trim();
  if (!to) return;
  const what = t("conn.write.copyCollection", { from: collection, to });
  if (!(await confirmProduction(host, conn, what))) return;
  const requestId = crypto.randomUUID();
  await host.background(
    t("mgmenu.copying", { from: collection, to }),
    t("mgmenu.dupFailed"),
    async () => {
      const r = await api.mongoDuplicateCollection(
        conn.id,
        requestId,
        db,
        collection,
        to,
      );
      host.refresh(conn.id, db);
      const indexes = t(
        r.indexes === 1 ? "mgmenu.indexOne" : "mgmenu.indexMany",
        {
          n: r.indexes.toLocaleString(locale()),
        },
      );
      return t("mgmenu.copied", {
        docs: r.documents.toLocaleString(locale()),
        indexes,
        to,
      });
    },
    () => api.cancelQuery(conn.id, requestId),
  );
}

export async function editValidation(
  conn: Connection,
  db: string,
  collection: string,
  host: Host,
) {
  const current = await api.mongoGetValidation(conn.id, db, collection);
  const v = await host.prompt({
    title: t("mgmenu.valTitle", { name: collection }),
    message: t("mgmenu.valText"),
    fields: [
      {
        name: "validator",
        label: t("mgmenu.validator"),
        type: "textarea",
        value: current.validator,
      },
      {
        name: "level",
        label: t("mgmenu.level"),
        type: "select",
        value: current.level,
        options: [
          { value: "strict", label: t("mgmenu.levelStrict") },
          { value: "moderate", label: t("mgmenu.levelModerate") },
          { value: "off", label: t("mgmenu.levelOff") },
        ],
      },
      {
        name: "action",
        label: t("mgmenu.action"),
        type: "select",
        value: current.action,
        options: [
          { value: "error", label: t("mgmenu.actionError") },
          { value: "warn", label: t("mgmenu.actionWarn") },
        ],
      },
    ],
    submitLabel: t("mgmenu.valApply"),
  });
  if (!v) return;
  const ok = await confirmAction(host, conn, {
    title: t("mgmenu.valConfirmTitle"),
    message: t("mgmenu.valConfirmText", {
      name: `${db}.${collection}`,
      level: v.level,
      action: v.action,
    }),
    confirmLabel: t("common.apply"),
  });
  if (!ok) return;
  await api.mongoSetValidation(conn.id, db, collection, {
    validator: v.validator,
    level: v.level,
    action: v.action,
  });
  host.notify(t("mgmenu.valUpdated", { name: collection }));
}

export async function dropCollection(
  conn: Connection,
  db: string,
  collection: string,
  host: Host,
) {
  const ok = await confirmAction(host, conn, {
    title: t("mgmenu.dropCollTitle"),
    message: t("mgmenu.dropCollText", { name: `${db}.${collection}` }),
    confirmLabel: t("mgmenu.dropCollTitle"),
    typed: collection,
  });
  if (!ok) return;
  await api.mongoDropCollection(conn.id, db, collection);
  host.refresh(conn.id, db);
  host.notify(t("mgmenu.droppedColl", { name: collection }));
}

/** Empty collection…: every document goes, the collection itself stays. */
export async function emptyCollection(
  conn: Connection,
  db: string,
  collection: string,
  host: Host,
) {
  const ok = await confirmAction(host, conn, {
    title: t("mongo.empty.title"),
    message: t("mongo.empty.text", { db, collection }),
    confirmLabel: t("mongo.empty.confirm"),
    typed: collection,
  });
  if (!ok) return;
  const deleted = await api.mongoEmptyCollection(conn.id, db, collection);
  host.notify(
    deleted === 1
      ? t("mongo.empty.doneOne", { collection })
      : t("mongo.empty.done", {
          collection,
          n: deleted.toLocaleString(locale()),
        }),
  );
}

// ---- Edit a document in place ----

/**
 * Edit document (JSON)…: the document, with its pending changes, as relaxed Extended JSON in a
 * dialog. What comes back replaces the document when applied; its `_id` cannot change. Text that
 * is not accepted reopens the dialog with the reason, so the typing is not lost.
 */
export async function editDocumentJson(
  host: Host,
  editing: Editing,
  row: number,
  stored: unknown,
) {
  const { pending, setPending } = editing;
  const current = effective(stored, pending, row);
  let text = JSON.stringify(relaxed(current), null, 2);
  let problem: string | undefined;
  for (;;) {
    const values = await host.prompt({
      title: t("mgmenu.editDocTitle"),
      message: problem
        ? t("mgmenu.notAccepted", { problem })
        : t("mgmenu.editDocText"),
      fields: [
        {
          name: "json",
          label: t("mgmenu.document"),
          type: "textarea",
          value: text,
          required: true,
        },
      ],
      submitLabel: t("mgmenu.done"),
    });
    if (!values) return;
    text = values.json;
    try {
      const edited = keepTypes(current, await api.mongoParseDocument(text));
      if (!sameJson(idOf(edited), idOf(stored)))
        throw new Error(t("mgmenu.idFixed"));
      if (!sameJson(edited, current))
        setPending(setDocument(pending, row, stored, edited));
      return;
    } catch (e) {
      problem = toAppError(e).message;
    }
  }
}
