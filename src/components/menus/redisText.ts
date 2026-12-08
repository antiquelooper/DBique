// Text the Redis menus put in the query editor or send to the AI: quoting in the syntax of the
// app's command tokenizer (`tokenize` in db/redis.rs), and the commands for one key or row.

import { t } from "../../lib/i18n";
import type { KeyItem } from "../../lib/types";

/**
 * One argument as the tokenizer reads it back to the same text: bare when it holds only safe
 * characters, else in double quotes with `\" \\ \n \r \t \xHH` escapes. Mirrors `quote_arg` in
 * db/redis_tools.rs, which also covers binary bytes.
 */
export function quoteArg(arg: string): string {
  if (/^[A-Za-z0-9_.:/@%+=,$-]+$/.test(arg)) return arg;
  let body = "";
  for (const c of arg) {
    const code = c.charCodeAt(0);
    if (c === '"' || c === "\\") body += `\\${c}`;
    else if (c === "\n") body += "\\n";
    else if (c === "\r") body += "\\r";
    else if (c === "\t") body += "\\t";
    else if (code < 0x20 || code === 0x7f)
      body += `\\x${code.toString(16).padStart(2, "0")}`;
    else body += c;
  }
  return `"${body}"`;
}

/** A command line from its words. */
export const command = (...words: string[]) => words.map(quoteArg).join(" ");

/** The command that reads a key of this type (TYPE for anything else). */
export function readCommand(type: string | null, key: string): string {
  // The tree shows a name that is not UTF-8 already escaped like redis-cli (it holds a byte of
  // 0x80 or more); it only needs quotes. shortcut: a UTF-8 name literally holding `\xac` looks the same.
  const k = /\\x[89a-f][0-9a-f]/.test(key) ? `"${key}"` : quoteArg(key);
  switch (type) {
    case "string":
      return `GET ${k}`;
    case "hash":
      return `HGETALL ${k}`;
    case "list":
      return `LRANGE ${k} 0 -1`;
    case "set":
      return `SMEMBERS ${k}`;
    case "zset":
      return `ZRANGE ${k} 0 -1 WITHSCORES`;
    case "stream":
      return `XRANGE ${k} - +`;
    case "ReJSON-RL":
      return `JSON.GET ${k}`;
    default:
      return `TYPE ${k}`;
  }
}

/** A glob that matches the keys starting with `prefix`. */
export const prefixGlob = (prefix: string) =>
  `${prefix.replace(/[\\*?[\]]/g, "\\$&")}*`;

/** `{"field": "a", "value": "b"}`-style JSON of one row, with the names the table shows. */
export function rowJson(type: string, row: KeyItem): string {
  switch (type) {
    case "hash":
      return JSON.stringify({ field: row.key, value: row.value });
    case "list":
      return JSON.stringify({ index: Number(row.key), value: row.value });
    case "set":
      return JSON.stringify({ member: row.value });
    case "zset":
      return JSON.stringify({ member: row.value, score: row.score });
    default: {
      let fields: unknown = row.value;
      try {
        fields = JSON.parse(row.value);
      } catch {
        // Shown as text.
      }
      return JSON.stringify({ id: row.key, fields });
    }
  }
}

/** Fields of a stream row (a JSON object) as XADD pairs; empty when it is not an object. */
function streamPairs(value: string): string[] {
  try {
    const parsed: unknown = JSON.parse(value);
    if (typeof parsed === "object" && parsed !== null && !Array.isArray(parsed))
      return Object.entries(parsed).flat();
  } catch {
    // Falls through to a placeholder.
  }
  return [];
}

/** Commands for one row, written into the editor as templates, never run. */
export function rowCommands(
  type: string,
  key: string,
  row: KeyItem,
): { label: string; text: string }[] {
  switch (type) {
    case "hash":
      return [
        {
          label: t("rdmenu.hset"),
          text: command("HSET", key, row.key ?? "", row.value),
        },
        {
          label: t("rdmenu.hdel"),
          text: command("HDEL", key, row.key ?? ""),
        },
      ];
    case "list":
      return [
        {
          label: t("rdmenu.lset"),
          text: command("LSET", key, row.key ?? "0", row.value),
        },
        {
          // LREM removes by value: count 1 takes the first match from the head.
          label: t("rdmenu.lrem"),
          text: command("LREM", key, "1", row.value),
        },
      ];
    case "set":
      return [
        { label: t("rdmenu.sadd"), text: command("SADD", key, row.value) },
        { label: t("rdmenu.srem"), text: command("SREM", key, row.value) },
      ];
    case "zset":
      return [
        {
          label: t("rdmenu.zadd"),
          text: command("ZADD", key, row.score ?? "0", row.value),
        },
        { label: t("rdmenu.zrem"), text: command("ZREM", key, row.value) },
      ];
    case "stream": {
      const pairs = streamPairs(row.value);
      return [
        {
          label: t("rdmenu.xadd"),
          text: command(
            "XADD",
            key,
            "*",
            ...(pairs.length ? pairs : ["field", "value"]),
          ),
        },
        {
          label: t("rdmenu.xdel"),
          text: command("XDEL", key, row.key ?? ""),
        },
      ];
    }
    default:
      return [];
  }
}
