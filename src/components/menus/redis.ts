import { createElement, Fragment, type ReactNode } from "react";
import { api } from "../../lib/api";
import type { Host, PromptField } from "../../lib/host";
import { locale, type TextKey, t as translate } from "../../lib/i18n";
import {
  confirmAction,
  confirmMonitor,
  confirmProduction,
} from "../../lib/protect";
import type {
  Connection,
  KeyCount,
  KeyEdit,
  ObjectNode,
  RedisExportReport,
  RedisImportReport,
} from "../../lib/types";
import { formatBytes } from "../../lib/util";
import type { MenuEntry } from "../ContextMenu";
import type { EngineMenus } from ".";
import { attempt } from "./attempt";
import { prefixGlob, readCommand } from "./redisText";

/** Redis right-click items. */

const count = (n: number) =>
  translate(n === 1 ? "rdmenu.keyOne" : "rdmenu.keyMany", {
    n: n.toLocaleString(locale()),
  });

/** A sentence of text and <code> pieces for a confirm dialog (which wraps it in a <p>). */
const lines = (...parts: ReactNode[]) =>
  createElement(Fragment, null, ...parts);
const code = (text: string) => createElement("code", null, text);
const br = () => createElement("br");

/** A database number from a form field. */
function dbNumber(text: string): string {
  const n = Number(text);
  if (text.trim() === "" || !Number.isInteger(n) || n < 0) {
    throw new Error(translate("rdmenu.dbBad"));
  }
  return String(n);
}

const dbField = (value: string): PromptField => ({
  name: "db",
  label: translate("menus.fieldDatabase"),
  type: "number",
  value,
  required: true,
});

// --- Connection ---

const serverPanels: (readonly [string, TextKey])[] = [
  ["redis.info", "menus.serverInfo"],
  ["redis.slowlog", "rdmenu.slowlog"],
  ["redis.clients", "rdmenu.clients"],
  ["redis.pubsub", "rdmenu.pubsub"],
  ["redis.monitor", "rdmenu.monitor"],
];

// --- Database ---

/** The reports of export and import say what happened and where. */
function exportSummary(r: RedisExportReport): string {
  const parts = [
    translate("rdmenu.exported", {
      keys: count(r.keys),
      size: formatBytes(r.bytes),
      path: r.path,
    }),
  ];
  if (r.skipped > 0) {
    parts.push(
      translate("rdmenu.skipped", {
        n: r.skipped.toLocaleString(locale()),
        errors: `${r.errors.slice(0, 3).join("; ")}${r.skipped > 3 ? "; …" : ""}`,
      }),
    );
  }
  if (!r.complete) parts.push(translate("rdmenu.timeLimitExport"));
  return parts.join(". ");
}

function importSummary(r: RedisImportReport): string {
  const parts = [
    translate("rdmenu.imported", {
      written: r.written.toLocaleString(locale()),
      keys: count(r.keys),
      path: r.path,
    }),
  ];
  if (r.existing > 0) {
    parts.push(
      translate("rdmenu.existing", { n: r.existing.toLocaleString(locale()) }),
    );
  }
  if (r.failed > 0) {
    parts.push(
      translate("rdmenu.failedN", {
        n: r.failed.toLocaleString(locale()),
        errors: r.errors.slice(0, 3).join("; "),
      }),
    );
  }
  return parts.join(". ");
}

/** Export of the whole database, or of the keys under `prefix`. */
const exportKeys = (conn: Connection, db: string, prefix: string, host: Host) =>
  host.background(
    translate("rdmenu.exportingKeys"),
    translate("menus.exportFailed"),
    async () => {
      const report = await api.redisExport(conn.id, db, prefix || null);
      return report && exportSummary(report);
    },
  );

async function importKeys(conn: Connection, db: string, host: Host) {
  const values = await host.prompt({
    title: translate("rdmenu.importTitle", { db }),
    message: translate("rdmenu.importText"),
    fields: [
      {
        name: "mode",
        label: translate("rdmenu.existingKeys"),
        type: "select",
        value: "skip",
        options: [
          { value: "skip", label: translate("rdmenu.keep") },
          { value: "overwrite", label: translate("rdmenu.replace") },
        ],
      },
    ],
    submitLabel: translate("menus.chooseFile"),
  });
  if (!values) return;
  const overwrite = values.mode === "overwrite";
  if (
    overwrite
      ? !(await confirmAction(host, conn, {
          title: translate("rdmenu.replaceTitle"),
          message: translate("rdmenu.replaceText", { db, conn: conn.name }),
          confirmLabel: translate("menus.chooseFile"),
        }))
      : !(await confirmProduction(
          host,
          conn,
          translate("conn.write.importKeys", { db }),
        ))
  ) {
    return;
  }
  await host.background(
    translate("rdmenu.importingKeys"),
    translate("menus.importFailed"),
    async () => {
      const report = await api.redisImport(conn.id, db, overwrite);
      if (!report) return null;
      host.keysChanged(conn.id);
      return importSummary(report);
    },
  );
}

async function flushDb(conn: Connection, db: string, host: Host) {
  const ok = await confirmAction(host, conn, {
    title: translate("rdmenu.flushTitle", { db }),
    message: translate("rdmenu.flushText", { db, conn: conn.name }),
    confirmLabel: translate("rdmenu.flushConfirm"),
    typed: `db${db}`,
  });
  if (!ok) return;
  await api.redisFlushDb(conn.id, db);
  host.keysChanged(conn.id);
  host.notify(translate("rdmenu.flushed", { db }));
}

// --- Folder ---

/** Counts the keys below `prefix` under a busy notice that goes away when done; null when there are none or counting failed (the notice then says so). */
async function preview(
  conn: Connection,
  db: string,
  prefix: string,
  host: Host,
) {
  let found: KeyCount | undefined;
  await host.background(
    translate("rdmenu.counting", { pattern: `${prefix}*` }),
    translate("rdmenu.countFailed"),
    async () => {
      found = await api.redisCountKeys(conn.id, db, prefix);
      return null;
    },
  );
  if (!found) return null;
  if (found.count === 0) {
    host.notify(translate("rdmenu.noMatch", { pattern: `${prefix}*` }));
    return null;
  }
  return found;
}

const atLeast = (c: { count: number; complete: boolean }) =>
  c.complete
    ? count(c.count)
    : translate("rdmenu.atLeast", { what: count(c.count) });

async function deleteByPattern(
  conn: Connection,
  db: string,
  prefix: string,
  host: Host,
) {
  const pattern = `${prefix}*`;
  const found = await preview(conn, db, prefix, host);
  if (!found) return;
  const more = found.count - found.sample.length;
  const ok = await confirmAction(host, conn, {
    title: translate("rdmenu.deleteTitle"),
    message: lines(
      translate("rdmenu.deleteTextA", {
        count: atLeast(found),
        conn: conn.name,
        db,
      }),
      code(pattern),
      translate("rdmenu.deleteTextB", {
        count: atLeast(found),
        conn: conn.name,
        db,
      }),
      br(),
      translate("rdmenu.firstKeys"),
      code(found.sample.join("  ")),
      more > 0
        ? translate("rdmenu.andMore", { n: more.toLocaleString(locale()) })
        : "",
    ),
    confirmLabel: translate("rdmenu.deleteConfirm", { count: atLeast(found) }),
    typed: pattern,
  });
  if (!ok) return;
  await host.background(
    translate("rdmenu.deleting", { pattern }),
    translate("rdmenu.deleteFailed"),
    async () => {
      const report = await api.redisDeleteKeys(conn.id, db, prefix);
      host.keysChanged(conn.id);
      const done = translate("rdmenu.deleted", {
        keys: count(report.changed),
        pattern,
      });
      return report.complete ? done : `${done}. ${translate("rdmenu.partial")}`;
    },
  );
}

async function expireByPattern(
  conn: Connection,
  db: string,
  prefix: string,
  remove: boolean,
  host: Host,
) {
  const pattern = `${prefix}*`;
  let seconds: number | null = null;
  if (!remove) {
    const v = await host.prompt({
      title: translate("rdmenu.setTtlAll"),
      message: translate("rdmenu.setTtlAllText", { pattern, db }),
      fields: [
        {
          name: "seconds",
          label: translate("rdmenu.ttlSeconds"),
          type: "number",
          required: true,
        },
      ],
      submitLabel: translate("menus.next"),
    });
    if (!v) return;
    seconds = Number(v.seconds);
    if (!Number.isInteger(seconds) || seconds <= 0) {
      throw new Error(translate("rdmenu.ttlBad"));
    }
  }
  const found = await preview(conn, db, prefix, host);
  if (!found) return;
  const ok = await confirmAction(host, conn, {
    title: translate(remove ? "rdmenu.removeTtlAll" : "rdmenu.setTtlAll"),
    message: remove
      ? translate("rdmenu.removeTtlText", {
          count: atLeast(found),
          pattern,
          db,
        })
      : translate("rdmenu.setTtlText", {
          seconds: seconds ?? 0,
          count: atLeast(found),
          pattern,
          db,
        }),
    confirmLabel: translate(remove ? "rdmenu.removeTtl" : "rdmenu.setTtl"),
    danger: false,
  });
  if (!ok) return;
  await host.background(
    translate(remove ? "rdmenu.removingTtls" : "rdmenu.settingTtls"),
    translate("rdmenu.ttlFailed"),
    async () => {
      const r = await api.redisExpireKeys(conn.id, db, prefix, seconds);
      const done = r.complete ? "" : `. ${translate("rdmenu.partial")}`;
      return (
        (remove
          ? translate("rdmenu.ttlRemoved", {
              keys: count(r.changed),
              matched: r.matched.toLocaleString(locale()),
              pattern,
            })
          : translate("rdmenu.ttlSet", { keys: count(r.changed), pattern })) +
        done
      );
    },
  );
}

// --- Key ---

/** The key's own database and name; the type may be unknown. */
interface Target {
  conn: Connection;
  db: string;
  key: string;
  type: string | null;
}

async function renameKey({ conn, db, key }: Target, host: Host) {
  const v = await host.prompt({
    title: translate("rdmenu.renameKey"),
    fields: [
      {
        name: "to",
        label: translate("menus.newName"),
        value: key,
        required: true,
      },
      {
        name: "overwrite",
        label: translate("rdmenu.overwrite"),
        type: "checkbox",
      },
    ],
    submitLabel: translate("menus.rename"),
  });
  if (!v || v.to === key) return;
  const what = translate("conn.write.renameKey", { from: key, to: v.to });
  if (!(await confirmProduction(host, conn, what))) return;
  await api.redisKeyRename(conn.id, db, key, v.to, v.overwrite === "true");
  host.keysChanged(conn.id);
  host.notify(translate("rdmenu.renamedTo", { name: v.to }));
}

/** COPY within the server; `duplicate` suggests `<key>:copy` in the same database. */
async function copyKey(
  { conn, db, key }: Target,
  duplicate: boolean,
  host: Host,
) {
  const v = await host.prompt({
    title: translate(duplicate ? "rdmenu.duplicateKey" : "rdmenu.copyKeyTo"),
    message: duplicate ? undefined : translate("rdmenu.copyText"),
    fields: [
      {
        name: "to",
        label: translate("menus.newName"),
        value: duplicate ? `${key}:copy` : key,
        required: true,
      },
      ...(duplicate ? [] : [dbField(db)]),
      ...(duplicate
        ? []
        : [
            {
              name: "replace",
              label: translate("rdmenu.overwrite"),
              type: "checkbox" as const,
            },
          ]),
    ],
    submitLabel: translate(duplicate ? "rdmenu.duplicate" : "common.copy"),
  });
  if (!v) return;
  const toDb = duplicate ? db : dbNumber(v.db);
  const what = translate("conn.write.copyKey", {
    from: key,
    to: v.to,
    db: toDb,
  });
  if (!(await confirmProduction(host, conn, what))) return;
  await api.redisKeyCopy(conn.id, db, key, toDb, v.to, v.replace === "true");
  host.keysChanged(conn.id);
  host.notify(
    toDb === db
      ? translate("rdmenu.copiedTo", { name: v.to })
      : translate("rdmenu.copiedToDb", { name: v.to, db: toDb }),
  );
}

async function moveKey({ conn, db, key }: Target, host: Host) {
  const v = await host.prompt({
    title: translate("rdmenu.moveTitle"),
    message: translate("rdmenu.moveText"),
    fields: [dbField("")],
    submitLabel: translate("rdmenu.move"),
  });
  if (!v) return;
  const toDb = dbNumber(v.db);
  const what = translate("conn.write.moveKey", { key, db: toDb });
  if (!(await confirmProduction(host, conn, what))) return;
  await api.redisKeyMove(conn.id, db, key, toDb);
  host.keysChanged(conn.id);
  host.notify(translate("rdmenu.moved", { key, db: toDb }));
}

async function setTtl({ conn, db, key }: Target, host: Host) {
  const v = await host.prompt({
    title: translate("rdmenu.setTtl"),
    message: translate("rdmenu.ttlText"),
    fields: [
      {
        name: "seconds",
        label: translate("rdmenu.ttlSeconds"),
        type: "number",
        required: true,
      },
    ],
    submitLabel: translate("rdmenu.setTtl"),
  });
  if (!v) return;
  const seconds = Number(v.seconds);
  if (!Number.isInteger(seconds) || seconds <= 0) {
    throw new Error(translate("rdmenu.ttlBad"));
  }
  const what = translate("conn.write.keyTtl", { key });
  if (!(await confirmProduction(host, conn, what))) return;
  const edit: KeyEdit = { op: "expire", ttlMs: seconds * 1000 };
  await api.redisKeyEdit(conn.id, db, key, edit);
  host.notify(translate("rdmenu.expiresIn", { key, seconds }));
}

async function deleteKey({ conn, db, key }: Target, host: Host) {
  const ok = await confirmAction(host, conn, {
    title: translate("rdmenu.deleteKeyTitle"),
    message: translate("rdmenu.deleteKeyText", { key, db }),
    confirmLabel: translate("menus.deleteBtn"),
  });
  if (!ok) return;
  await api.redisKeyEdit(conn.id, db, key, { op: "delete" });
  host.keysChanged(conn.id);
}

async function copyValue({ conn, db, key }: Target, host: Host) {
  const page = await api.redisKeyPage(conn.id, db, key, "0", 1, null);
  host.copy(
    page.items[0]?.value ?? "",
    translate(page.truncated ? "rdmenu.valueFirstMiB" : "menus.whatValue"),
  );
}

/** The commands that recreate the key, to the clipboard. */
async function recreate({ conn, db, key }: Target, host: Host) {
  const script = await api.redisKeyScript(conn.id, db, key);
  host.copy(
    script.text,
    translate(
      script.truncated ? "menus.redisRecreateTruncated" : "menus.redisRecreate",
    ),
  );
}

async function inspect(
  { conn, db, key }: Target,
  host: Host,
  what: "memory" | "object",
) {
  const s = await api.redisKeyStats(conn.id, db, key);
  if (what === "memory") {
    host.notify(
      s.memoryBytes === null
        ? translate("rdmenu.noMemory")
        : translate("rdmenu.uses", {
            key,
            size: formatBytes(s.memoryBytes),
            bytes: s.memoryBytes.toLocaleString(locale()),
          }),
    );
    return;
  }
  const parts = [
    s.encoding && translate("rdmenu.encoding", { v: s.encoding }),
    s.refcount !== null && translate("rdmenu.refcount", { v: s.refcount }),
    s.idleSecs !== null && translate("rdmenu.idle", { v: s.idleSecs }),
  ].filter(Boolean);
  host.notify(`${key}: ${parts.join(", ") || translate("rdmenu.noObject")}`);
}

async function copyToConnection({ conn, db, key }: Target, host: Host) {
  const targets = host.connections.filter((c) => c.kind === "redis");
  const v = await host.prompt({
    title: translate("rdmenu.toConnTitle"),
    message: translate("rdmenu.toConnText"),
    fields: [
      {
        name: "conn",
        label: translate("rdmenu.connection"),
        type: "select",
        value: conn.id,
        options: targets.map((c) => ({
          value: c.id,
          label:
            c.id === conn.id
              ? translate("rdmenu.thisOne", { name: c.name })
              : c.name,
        })),
      },
      dbField(db),
      {
        name: "name",
        label: translate("menus.newName"),
        value: key,
        required: true,
      },
      {
        name: "replace",
        label: translate("rdmenu.overwrite"),
        type: "checkbox",
      },
    ],
    submitLabel: translate("menus.next"),
  });
  if (!v) return;
  const target = targets.find((c) => c.id === v.conn);
  if (!target) throw new Error(translate("rdmenu.connGone"));
  const toDb = dbNumber(v.db);
  const replace = v.replace === "true";
  // The copy writes on the target, so its production flag is the one that matters.
  const ok = await confirmAction(host, target, {
    title: translate("rdmenu.toConnTitle"),
    message: translate(
      replace ? "rdmenu.toConnConfirmReplace" : "rdmenu.toConnConfirm",
      { key, db, from: conn.name, name: v.name, toDb, to: target.name },
    ),
    confirmLabel: translate("common.copy"),
    danger: replace,
  });
  if (!ok) return;
  await api.redisKeyCopyTo(conn.id, db, key, {
    connId: target.id,
    db: toDb,
    name: v.name,
    replace,
  });
  host.keysChanged(target.id);
  host.notify(
    translate("rdmenu.copiedOn", { name: v.name, conn: target.name }),
  );
}

export const redisMenus: EngineMenus = {
  connection: (conn, host) => [
    ...serverPanels.map(([panel, titleKey]) => ({
      label: translate(titleKey),
      onSelect: attempt(host, async () => {
        // MONITOR warns first, and a production connection refuses it.
        if (panel === "redis.monitor" && !(await confirmMonitor(host, conn))) {
          return;
        }
        host.openPanel({
          connId: conn.id,
          panel,
          title: { key: titleKey },
          key: panel,
        });
      }),
    })),
  ],

  database: (conn, db, host) => [
    {
      label: translate("rdmenu.countKeys"),
      onSelect: attempt(host, async () => {
        const n = await api.redisDbSize(conn.id, db);
        host.notify(translate("rdmenu.dbHas", { db, keys: count(n) }));
      }),
    },
    {
      label: translate("rdmenu.newKey"),
      disabled: conn.readOnly,
      onSelect: () => host.newKey(conn.id, db),
    },
    {
      label: translate("redismem.menu"),
      onSelect: () =>
        host.openPanel({
          connId: conn.id,
          db,
          panel: "redis.memory",
          title: { key: "redismem.title", params: { db } },
          key: `memory:${db}`,
        }),
    },
    "separator",
    {
      label: translate("rdmenu.exportKeys"),
      onSelect: attempt(host, () => exportKeys(conn, db, "", host)),
    },
    {
      label: translate("rdmenu.importKeys"),
      disabled: conn.readOnly,
      onSelect: attempt(host, () => importKeys(conn, db, host)),
    },
    "separator",
    {
      label: translate("rdmenu.flush"),
      danger: true,
      disabled: conn.readOnly,
      onSelect: attempt(host, () => flushDb(conn, db, host)),
    },
  ],

  keyFolder: (conn, db, prefix, host) => {
    const pattern = `${prefix}*`;
    return [
      {
        label: translate("rdmenu.countKeys"),
        onSelect: attempt(host, () =>
          host.background(
            translate("rdmenu.countingPattern", { pattern }),
            translate("rdmenu.countFailed"),
            async () => {
              const c = await api.redisCountKeys(conn.id, db, prefix);
              return translate(
                c.complete ? "rdmenu.countResult" : "rdmenu.countResultLeast",
                { pattern, keys: count(c.count), db },
              );
            },
          ),
        ),
      },
      {
        label: translate("rdmenu.memoryUsage"),
        onSelect: attempt(host, () =>
          host.background(
            translate("rdmenu.measuring", { pattern }),
            translate("rdmenu.measureFailed"),
            async () => {
              const m = await api.redisMemoryKeys(conn.id, db, prefix);
              return m.complete
                ? translate("rdmenu.measured", {
                    pattern,
                    size: formatBytes(m.bytes),
                    keys: count(m.keys),
                  })
                : translate("rdmenu.measuredSample", {
                    pattern,
                    size: formatBytes(m.bytes),
                    keys: m.keys.toLocaleString(locale()),
                  });
            },
          ),
        ),
      },
      "separator",
      {
        label: translate("rdmenu.setTtlAllItem"),
        disabled: conn.readOnly,
        onSelect: attempt(host, () =>
          expireByPattern(conn, db, prefix, false, host),
        ),
      },
      {
        label: translate("rdmenu.removeTtlAllItem"),
        disabled: conn.readOnly,
        onSelect: attempt(host, () =>
          expireByPattern(conn, db, prefix, true, host),
        ),
      },
      "separator",
      {
        label: translate("rdmenu.exportKeys"),
        onSelect: attempt(host, () => exportKeys(conn, db, prefix, host)),
      },
      {
        label: translate("rdmenu.copyPattern"),
        onSelect: () =>
          host.copy(prefixGlob(prefix), translate("rdmenu.thePattern")),
      },
      "separator",
      {
        label: translate("rdmenu.deleteByPattern"),
        danger: true,
        disabled: conn.readOnly,
        onSelect: attempt(host, () => deleteByPattern(conn, db, prefix, host)),
      },
    ];
  },

  object: (conn, node: ObjectNode, host) => {
    const t: Target = {
      conn,
      db: node.path[0],
      key: node.name,
      type: node.meta,
    };
    const textType = t.type === "string" || t.type === "ReJSON-RL";
    const run = (work: () => Promise<void>) => attempt(host, work);
    return [
      {
        label: translate("rdmenu.reveal"),
        onSelect: () => host.revealKey(conn.id, t.db, t.key),
      },
      "separator",
      {
        label: translate("mgmenu.renameSubmit"),
        disabled: conn.readOnly,
        onSelect: run(() => renameKey(t, host)),
      },
      {
        label: translate("rdmenu.copyTo"),
        disabled: conn.readOnly,
        onSelect: run(() => copyKey(t, false, host)),
      },
      {
        label: translate("rdmenu.moveTo"),
        disabled: conn.readOnly,
        onSelect: run(() => moveKey(t, host)),
      },
      {
        label: translate("mongo.menu.duplicate"),
        disabled: conn.readOnly,
        onSelect: run(() => copyKey(t, true, host)),
      },
      "separator",
      {
        label: translate("rdmenu.setTtlItem"),
        disabled: conn.readOnly,
        onSelect: run(() => setTtl(t, host)),
      },
      {
        label: translate("rdmenu.removeTtl"),
        disabled: conn.readOnly,
        onSelect: run(async () => {
          const what = translate("conn.write.keyTtl", { key: t.key });
          if (!(await confirmProduction(host, conn, what))) return;
          await api.redisKeyEdit(conn.id, t.db, t.key, { op: "persist" });
          host.notify(translate("rdmenu.noLongerExpires", { key: t.key }));
        }),
      },
      "separator",
      {
        label: translate("common.copy"),
        items: [
          {
            label: translate("rdmenu.valueText"),
            disabled: !textType,
            onSelect: run(() => copyValue(t, host)),
          },
          {
            label: translate("rdmenu.readCommand"),
            onSelect: () =>
              host.copy(
                readCommand(t.type, t.key),
                translate("menus.redisReadCommand"),
              ),
          },
          {
            label: translate("rdmenu.recreateCommand"),
            onSelect: run(() => recreate(t, host)),
          },
        ],
      },
      {
        label: translate("rdmenu.inspect"),
        items: [
          {
            label: translate("rdmenu.memoryUsage"),
            onSelect: run(() => inspect(t, host, "memory")),
          },
          {
            label: translate("rdmenu.encodingItem"),
            onSelect: run(() => inspect(t, host, "object")),
          },
        ],
      },
      "separator",
      {
        label: translate("rdmenu.toConnection"),
        onSelect: run(() => copyToConnection(t, host)),
      },
      "separator",
      {
        label: translate("menus.delete"),
        danger: true,
        disabled: conn.readOnly,
        onSelect: run(() => deleteKey(t, host)),
      },
    ] satisfies MenuEntry[];
  },
};
