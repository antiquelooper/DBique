import { collectionRef } from "../components/menus/mongoQuery";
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

const mysqlIdent = (s: string) => `\`${s.replace(/`/g, "``")}\``;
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
    case "mysql": {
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
    case "sqlite":
      return `SELECT * FROM ${sqlIdent(node.name)} LIMIT 100;`;
    // Always schema-qualified (`public` too): the server's search_path may not list it.
    case "postgres":
      return `SELECT * FROM ${sqlIdent(node.path[1])}.${sqlIdent(node.name)} LIMIT 100;`;
  }
}

export const DEFAULT_PORT: Record<Kind, number> = {
  mysql: 3306,
  postgres: 5432,
  sqlite: 0,
  mongodb: 27017,
  redis: 6379,
};

export const KIND_LABEL: Record<Kind, string> = {
  mysql: "MySQL",
  postgres: "PostgreSQL",
  sqlite: "SQLite",
  mongodb: "MongoDB",
  redis: "Redis",
};

/** Where a connection points, as the tree and the status bar show it: `host:port`, or a SQLite file's name (`file` is the full path, for a tooltip). */
export const connAddress = (
  c: Pick<Connection, "kind" | "host" | "port" | "file">,
) =>
  c.kind === "sqlite"
    ? (c.file ?? "").replace(/^.*[\\/]/, "")
    : `${c.host}:${c.port}`;

/** 1536 -> "1.5 KB". */
export function formatBytes(n: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  let v = n;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${i === 0 ? v : v.toFixed(1)} ${units[i]}`;
}

/** 850 -> "850 ms", 2340 -> "2.3 s". */
export const formatMs = (ms: number) =>
  ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`;
