import { api } from "../../lib/api";
import {
  type Editing,
  REVERT,
  setCell,
  toggleDeleted,
} from "../../lib/editing";
import type { Host } from "../../lib/host";
import { locale, t } from "../../lib/i18n";
import type { Connection } from "../../lib/types";
import type { MenuEntry } from "../ContextMenu";
import { clearRow } from "../editing/mongo";
import type { GridMenuAt } from "../results/ResultGrid";
import { joinGroups } from ".";
import { attempt } from "./attempt";
import { editDocumentJson } from "./mongoActions";
import * as q from "./mongoQuery";

// Right-click items of the MongoDB result views (document cards, JSON view, table view). Copying
// and read-only queries (filters, sorts, following an ObjectId) run or copy right away; generated
// statements go to the clipboard, never to a tab.

export interface DocContext {
  conn: Connection;
  db?: string;
  /** The query text that produced the result. */
  query: string;
  host: Host;
}

const dbOf = (ctx: DocContext) => ctx.db ?? ctx.conn.database ?? undefined;

/** Copy and Generate items for the documents (one card, or the selected table rows). */
export function documentEntries(ctx: DocContext, docs: unknown[]): MenuEntry[] {
  const { host } = ctx;
  const source = q.querySource(ctx.query);
  const doc = docs[0];
  const what =
    docs.length === 1
      ? t("mgmenu.docOne")
      : t("mgmenu.docMany", { n: docs.length.toLocaleString(locale()) });
  const asJson = (pick: (d: unknown) => unknown) =>
    JSON.stringify(docs.length === 1 ? pick(doc) : docs.map(pick), null, 2);
  const copy: MenuEntry = {
    label:
      docs.length === 1
        ? t("common.copy")
        : t("mgmenu.copyMany", { n: docs.length.toLocaleString(locale()) }),
    items: [
      {
        label: "JSON (relaxed)",
        onSelect: () =>
          host.copy(asJson(q.relaxed), t("mgmenu.asJson", { what })),
      },
      {
        label: "Extended JSON (canonical)",
        onSelect: () =>
          host.copy(
            asJson((d) => d),
            t("mgmenu.asExtended", { what }),
          ),
      },
      {
        label: t("mgmenu.idValue"),
        disabled: !docs.every(q.hasId),
        onSelect: () =>
          host.copy(
            docs.map((d) => q.idText(q.idOf(d))).join("\n"),
            docs.length === 1 ? "_id" : "_ids",
          ),
      },
    ],
  };
  if (!source) {
    return [
      copy,
      {
        label: t("mgmenu.generateNeedsFind"),
        disabled: true,
        items: [],
      },
    ];
  }
  const { collection, projected } = source;
  const generate = (
    label: string,
    what: string,
    build: (collection: string, doc: unknown) => string,
    disabled = false,
  ): MenuEntry => ({
    label,
    disabled,
    onSelect: () => host.copy(build(collection, doc), what),
  });
  const noId = !q.hasId(doc);
  const note = projected ? ` ${t("mgmenu.projectedNote")}` : "";
  return [
    copy,
    {
      label: t(
        docs.length > 1 ? "mgmenu.generateClicked" : "mongo.menu.generate",
      ),
      items: [
        generate(
          t("mgmenu.findByIdLabel"),
          t("menus.mongoFindById", { collection }),
          q.findByIdQuery,
          noId,
        ),
        generate(
          `${t("mgmenu.insertCopyLabel")}${note}`,
          t("menus.mongoInsertCopy", { collection }),
          q.insertCopyQuery,
          projected,
        ),
      ],
    },
  ];
}

/** Picks the collection an ObjectId points to (guessed from the field name) and shows the document. */
async function followObjectId(ctx: DocContext, path: string, id: unknown) {
  const db = dbOf(ctx);
  if (!db) return;
  const nodes = await api.listObjects(ctx.conn.id, [db], null);
  const names = nodes
    .filter((n) => n.kind === "collection")
    .map((n) => n.name)
    .sort();
  if (names.length === 0) {
    ctx.host.notify(t("mgmenu.noCollections", { db }), "error");
    return;
  }
  const field = path.split(".").filter((s) => !/^\d+$/.test(s));
  const values = await ctx.host.prompt({
    title: t("mgmenu.followIdTitle"),
    message: t("mgmenu.followIdText", { db }),
    fields: [
      {
        name: "collection",
        label: t("mgmenu.collection"),
        type: "select",
        options: names.map((n) => ({ value: n, label: n })),
        value:
          q.guessCollection(field[field.length - 1] ?? path, names) ?? names[0],
      },
    ],
    submitLabel: t("mgmenu.find"),
  });
  if (values) {
    ctx.host.runQuery(ctx.conn.id, q.findRun(values.collection, { _id: id }), {
      db,
    });
  }
}

/**
 * Items for one field. `value` is canonical Extended JSON, or undefined for a column header and
 * for a cell the document does not have; `docs` are the documents to offer document items for.
 */
export function fieldEntries(
  ctx: DocContext,
  path: string,
  value: unknown,
  docs: unknown[],
): MenuEntry[] {
  const { host } = ctx;
  const source = q.querySource(ctx.query);
  const db = dbOf(ctx);
  const present = value !== undefined;
  const run = (query: string) => host.runQuery(ctx.conn.id, query, { db });

  const basics: MenuEntry[] = [
    {
      label: t("mgmenu.copyPath"),
      onSelect: () => host.copy(path, t("mgmenu.path")),
    },
  ];
  if (present) {
    basics.push({
      label: t("mgmenu.copyValue"),
      onSelect: () =>
        host.copy(
          JSON.stringify(q.relaxed(value), null, 2),
          t("menus.whatValue"),
        ),
    });
  }

  const searches: MenuEntry[] = [];
  if (source) {
    const filter = (condition: unknown) => () =>
      run(q.findRun(source.collection, { [path]: condition }));
    if (present) {
      searches.push({
        label: t("menus.filter"),
        items: [
          { label: t("menus.filterEq"), onSelect: filter(value) },
          { label: t("menus.filterNe"), onSelect: filter({ $ne: value }) },
        ],
      });
    }
    searches.push(
      {
        label: t("mgmenu.sortAsc"),
        onSelect: () => run(q.sortRun(source, path, 1)),
      },
      {
        label: t("mgmenu.sortDesc"),
        onSelect: () => run(q.sortRun(source, path, -1)),
      },
    );
  } else {
    searches.push({
      label: t("mgmenu.needsFind"),
      disabled: true,
      onSelect: () => {},
    });
  }

  const follow: MenuEntry[] =
    present && q.isObjectId(value) && path !== "_id"
      ? [
          {
            label: t("mgmenu.followId"),
            disabled: !db,
            onSelect: attempt(host, () => followObjectId(ctx, path, value)),
          },
        ]
      : [];
  const document: MenuEntry[] =
    docs.length > 0
      ? [{ label: t("mgmenu.document"), items: documentEntries(ctx, docs) }]
      : [];
  return joinGroups(basics, searches, follow, document);
}

/** The table view's menu: a column header, or a cell with the selected rows as documents. */
export function gridEntries(
  ctx: DocContext,
  documents: unknown[],
  columns: string[],
  at: GridMenuAt,
): MenuEntry[] {
  const column = columns[at.col];
  if (column === undefined) return [];
  if (at.row < 0) return fieldEntries(ctx, column, undefined, []);
  const doc = documents[at.row];
  if (doc === undefined) return [];
  // The clicked row first: Generate acts on the first document, Copy on all of them.
  const others = at.rows
    .filter((i) => i !== at.row)
    .map((i) => documents[i])
    .filter((d) => d !== undefined);
  return fieldEntries(ctx, column, (doc as Record<string, unknown>)[column], [
    doc,
    ...others,
  ]);
}

// ---- Editing in place: the result's changes go through `editing`, never to the server here ----

/** Revert document (when it has changes) and Edit document (JSON)… for the document in `row`. */
export function documentEditEntries(
  ctx: DocContext,
  editing: Editing,
  row: number,
  doc: unknown,
): MenuEntry[] {
  const { pending, setPending } = editing;
  const deleted = pending.deleted.has(row);
  const changed = pending.cells.has(row) || pending.replaced.has(row);
  const items: MenuEntry[] = [];
  if (changed && !deleted) {
    items.push({
      label: t("mgmenu.revertDoc"),
      onSelect: () => setPending(clearRow(pending, row)),
    });
  }
  items.push({
    label: t("mgmenu.editDoc"),
    disabled: deleted,
    onSelect: attempt(ctx.host, () =>
      editDocumentJson(ctx.host, editing, row, doc),
    ),
  });
  return items;
}

/** Edit items of a document card, or of one field of it (`path`): Revert field, the document items, Delete. */
export function docEditEntries(
  ctx: DocContext,
  editing: Editing,
  row: number,
  doc: unknown,
  path?: string,
): MenuEntry[] {
  const { pending, setPending } = editing;
  const deleted = pending.deleted.has(row);
  const items: MenuEntry[] = [];
  if (path !== undefined && !deleted && pending.cells.get(row)?.has(path)) {
    items.push({
      label: t("mgmenu.revertField"),
      onSelect: () => setPending(setCell(pending, row, path, REVERT)),
    });
  }
  items.push(...documentEditEntries(ctx, editing, row, doc), {
    label: deleted ? t("mgmenu.restoreDoc") : t("mgmenu.deleteDoc"),
    danger: !deleted,
    onSelect: () => setPending(toggleDeleted(pending, [row])),
  });
  return items;
}
