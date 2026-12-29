import { collectionRef } from "../components/menus/mongoQuery";
import { t } from "./i18n";
import type { AppError, Connection, Folder, Kind, ObjectNode } from "./types";

/** Normalizes a rejected invoke() (AppError) or any thrown value into an AppError. */
export function toAppError(e: unknown): AppError {
  if (typeof e === "object" && e !== null && "kind" in e && "message" in e) {
    return e as AppError;
  }
  return {
    kind: "internal",
    message: e instanceof Error ? e.message : String(e),
  };
}

/** A Redis tab's or the sidebar's database: the one picked, else the connection's default, else 0. */
export const redisDb = (conn: Connection, picked?: string | null) =>
  picked?.trim() || conn.database?.trim() || "0";

/** The database a tab runs in when none is picked: the connection's. A blank PostgreSQL one is the server's default, named after the user (else `postgres`). */
export const homeDb = (conn: Connection): string | null =>
  conn.kind === "postgres"
    ? conn.database?.trim() || conn.username?.trim() || "postgres"
    : conn.database;

export const byName = (a: { name: string }, b: { name: string }) =>
  a.name.localeCompare(b.name);

/** Folders as select options in tree order, labelled by full path: the closed select shows only
 * the label, where indentation would read as stray spaces and hide which parent it is under.
 * `exclude` drops that folder and its whole subtree. */
export function folderOptions(folders: Folder[], exclude?: string) {
  const out: { id: string; label: string }[] = [];
  const walk = (parentId: string | null, prefix: string) => {
    for (const f of folders
      .filter((f) => f.parentId === parentId)
      .sort(byName)) {
      if (f.id === exclude) continue;
      const label = prefix + f.name;
      out.push({ id: f.id, label });
      walk(f.id, `${label} › `);
    }
  };
  walk(null, "");
  return out;
}

/** Database a tree node belongs to: the node itself, or the first path segment of a nested leaf. */
export function databaseOf(node: ObjectNode): string | undefined {
  return node.kind === "database" || node.path.length > 1
    ? node.path[0]
    : undefined;
}

export const mysqlIdent = (s: string) => `\`${s.replace(/`/g, "``")}\``;
const sqlIdent = (s: string) => `"${s.replace(/"/g, '""')}"`;

/** A key as one argument for the Redis tokenizer: bare when safe, else double-quoted. */
export function redisArg(key: string): string {
  let body = "";
  for (const c of key) {
    const code = c.charCodeAt(0);
    if (c === '"' || c === "\\") body += `\\${c}`;
    else if (code < 0x20 || code === 0x7f)
      body += `\\x${code.toString(16).padStart(2, "0")}`;
    else body += c;
  }
  return body === key && /^[^\s"']+$/.test(key) ? key : `"${body}"`;
}

/** Read-only: double-clicking a tree leaf runs it right away. */
export function starterQuery(kind: Kind, node: ObjectNode): string {
  switch (kind) {
    case "mysql":
    case "mariadb": {
      const db = node.path.length > 1 ? `${mysqlIdent(node.path[0])}.` : "";
      return `SELECT * FROM ${db}${mysqlIdent(node.name)} LIMIT 100;`;
    }
    case "mongodb":
      return `${collectionRef(node.name)}.find({}).limit(100)`;
    case "redis": {
      const key = redisArg(node.name);
      switch (node.meta) {
        case "string":
          return `GET ${key}`;
        case "hash":
          return `HGETALL ${key}`;
        case "list":
          return `LRANGE ${key} 0 99`;
        case "set":
          return `SSCAN ${key} 0 COUNT 100`;
        case "zset":
          return `ZRANGE ${key} 0 99 WITHSCORES`;
        case "stream":
          return `XRANGE ${key} - + COUNT 100`;
        case "ReJSON-RL":
          return `JSON.GET ${key}`;
        default:
          return `TYPE ${key}`;
      }
    }
    case "sqlite": {
      // A bare name would find a table of `main` first; an attached one needs its schema.
      const db = node.path[0] === "main" ? "" : `${sqlIdent(node.path[0])}.`;
      return `SELECT * FROM ${db}${sqlIdent(node.name)} LIMIT 100;`;
    }
    // Always schema-qualified (`public` too): the server's search_path may not list it.
    case "postgres":
      return `SELECT * FROM ${sqlIdent(node.path[1])}.${sqlIdent(node.name)} LIMIT 100;`;
  }
}

/** The engine whose tools and editor a connection uses: MariaDB shares MySQL's, and the two can be compared with each other. */
export const engineOf = (kind: Kind) => (kind === "mariadb" ? "mysql" : kind);

export const DEFAULT_PORT: Record<Kind, number> = {
  mysql: 3306,
  mariadb: 3306,
  postgres: 5432,
  sqlite: 0,
  mongodb: 27017,
  redis: 6379,
};

export const KIND_LABEL: Record<Kind, string> = {
  mysql: "MySQL",
  mariadb: "MariaDB",
  postgres: "PostgreSQL",
  sqlite: "SQLite",
  mongodb: "MongoDB",
  redis: "Redis",
};

/** Where a connection points, as the tree and the editor header show it: `host:port`, or a SQLite file's name (`file` is the full path, for a tooltip). */
export const connAddress = (
  c: Pick<Connection, "kind" | "host" | "port" | "file">,
) =>
  c.kind === "sqlite"
    ? (c.file ?? "").replace(/^.*[\\/]/, "")
    : `${c.host}:${c.port}`;

/** The schema name a SQLite file attaches under at first: its name without the extension as a plain identifier, other than `main`, `temp` and `taken` (case ignored). */
export function attachName(path: string, taken: string[]): string {
  const stem = path.replace(/^.*[\\/]/, "").replace(/\.[^.]*$/, "");
  let base = stem.replace(/[^\p{L}\p{N}_]+/gu, "_") || "db";
  if (/^\p{N}/u.test(base)) base = `_${base}`;
  const used = new Set(["main", "temp", ...taken].map((s) => s.toLowerCase()));
  let name = base;
  for (let n = 2; used.has(name.toLowerCase()); n++) name = `${base}${n}`;
  return name;
}

/** 1536 -> "1.5 KB"; a missing size is "–". */
export function formatBytes(n: number | null | undefined): string {
  if (n === null || n === undefined) return "–";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  let v = n;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${i === 0 ? v : v.toFixed(1)} ${units[i]}`;
}

/** 12 -> "12 ms", 1250 -> "1.3 s", 42000 -> "42 s", 184000 -> "3 min 4 s". */
export function formatMs(ms: number): string {
  if (ms < 1000) return `${ms} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(ms < 10_000 ? 1 : 0)} s`;
  const secs = Math.round(ms / 1000);
  return `${Math.floor(secs / 60)} min ${secs % 60} s`;
}

/** 93784 -> "1d 2h 3m", 3725 -> "1h 2m", 125 -> "2m 5s". */
export function formatSeconds(secs: number): string {
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const u = (unit: "d" | "h" | "m" | "s", n: number) =>
    t(`panels.unit.${unit}`, { n });
  if (d > 0) return `${u("d", d)} ${u("h", h)} ${u("m", m)}`;
  if (h > 0) return `${u("h", h)} ${u("m", m)}`;
  return m > 0 ? `${u("m", m)} ${u("s", secs % 60)}` : u("s", secs);
}
