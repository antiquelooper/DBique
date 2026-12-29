import type { CommandDoc } from "../types";

// Completion in the Redis CLI: commands, subcommands and options from what the server documents,
// and key names where a key goes (looked up by the CLI with a SCAN).

/** Candidates offered at most. */
export const CHOICES = 20;

// The fallback for servers without COMMAND DOCS (before 7.0, or an ACL that refuses it): the core
// commands. The ones the CLI refuses (Pub/Sub, MONITOR, MULTI, blocking pops) are left out.
export const COMMANDS: readonly string[] =
  `ACL APPEND AUTH BGREWRITEAOF BGSAVE BITCOUNT BITFIELD
BITOP BITPOS CLEAR CLIENT CLUSTER COMMAND CONFIG COPY DBSIZE DEBUG DECR DECRBY DEL DUMP ECHO EVAL
EVALSHA EVAL_RO EVALSHA_RO EXISTS EXPIRE EXPIREAT EXPIRETIME FAILOVER FCALL FCALL_RO FLUSHALL
FLUSHDB FUNCTION GEOADD GEODIST GEOHASH GEOPOS GEORADIUS GEORADIUSBYMEMBER GEOSEARCH GEOSEARCHSTORE
GET GETBIT GETDEL GETEX GETRANGE GETSET HDEL HEXISTS HEXPIRE HGET HGETALL HINCRBY HINCRBYFLOAT
HKEYS HLEN HMGET HMSET HPERSIST HPEXPIRE HPTTL HRANDFIELD HSCAN HSET HSETNX HSTRLEN HTTL HVALS INCR
INCRBY INCRBYFLOAT INFO JSON.ARRAPPEND JSON.DEL JSON.GET JSON.MGET JSON.SET JSON.TYPE KEYS LASTSAVE
LATENCY LCS LINDEX LINSERT LLEN LMOVE LMPOP LOLWUT LPOP LPOS LPUSH LPUSHX LRANGE LREM LSET LTRIM
MEMORY MGET MIGRATE MODULE MOVE MSET MSETNX OBJECT PERSIST PEXPIRE PEXPIREAT PEXPIRETIME PFADD
PFCOUNT PFMERGE PING PSETEX PTTL PUBLISH PUBSUB RANDOMKEY RENAME RENAMENX REPLICAOF RESTORE ROLE
RPOP RPOPLPUSH RPUSH RPUSHX SADD SAVE SCAN SCARD SCRIPT SDIFF SDIFFSTORE SELECT SET SETBIT SETEX
SETNX SETRANGE SHUTDOWN SINTER SINTERCARD SINTERSTORE SISMEMBER SLOWLOG SMEMBERS SMISMEMBER SMOVE
SORT SORT_RO SPOP SRANDMEMBER SREM SSCAN STRLEN SUBSTR SUNION SUNIONSTORE SWAPDB TIME TOUCH TTL TYPE
UNLINK XACK XADD XAUTOCLAIM XCLAIM XDEL XGROUP XINFO XLEN XPENDING XRANGE XREAD XREADGROUP
XREVRANGE XSETID XTRIM ZADD ZCARD ZCOUNT ZDIFF ZDIFFSTORE ZINCRBY ZINTER ZINTERCARD ZINTERSTORE
ZLEXCOUNT ZMPOP ZMSCORE ZPOPMAX ZPOPMIN ZRANDMEMBER ZRANGE ZRANGEBYLEX ZRANGEBYSCORE ZRANGESTORE ZRANK
ZREM ZREMRANGEBYLEX ZREMRANGEBYRANK ZREMRANGEBYSCORE ZREVRANGE ZREVRANGEBYLEX ZREVRANGEBYSCORE
ZREVRANK ZSCAN ZSCORE ZUNION ZUNIONSTORE`.split(/\s+/);

/** Commands whose first argument is a key, also for modules that do not document theirs. */
const TAKES_KEY: ReadonlySet<string> = new Set(
  `APPEND BITCOUNT BITFIELD BITPOS COPY DECR DECRBY DEL DUMP EXISTS EXPIRE EXPIREAT EXPIRETIME GET
GETBIT GETDEL GETEX GETRANGE GETSET HDEL HEXISTS HEXPIRE HGET HGETALL HINCRBY HINCRBYFLOAT HKEYS
HLEN HMGET HMSET HPERSIST HPEXPIRE HPTTL HRANDFIELD HSCAN HSET HSETNX HSTRLEN HTTL HVALS INCR
INCRBY INCRBYFLOAT JSON.ARRAPPEND JSON.DEL JSON.GET JSON.SET JSON.TYPE LINDEX LINSERT LLEN LMOVE
LPOP LPOS LPUSH LPUSHX LRANGE LREM LSET LTRIM MOVE OBJECT PERSIST PEXPIRE PEXPIREAT PEXPIRETIME
PFADD PFCOUNT PSETEX PTTL RENAME RENAMENX RESTORE RPOP RPOPLPUSH RPUSH RPUSHX SADD SCARD SET SETBIT
SETEX SETNX SETRANGE SISMEMBER SMEMBERS SMISMEMBER SMOVE SORT SORT_RO SPOP SRANDMEMBER SREM SSCAN
STRLEN SUBSTR TOUCH TTL TYPE UNLINK XACK XADD XCLAIM XDEL XINFO XLEN XPENDING XRANGE XREVRANGE XTRIM
ZADD ZCARD ZCOUNT ZINCRBY ZLEXCOUNT ZMSCORE ZPOPMAX ZPOPMIN ZRANDMEMBER ZRANGE ZRANGEBYLEX
ZRANGEBYSCORE ZRANK ZREM ZREMRANGEBYLEX ZREMRANGEBYRANK ZREMRANGEBYSCORE ZREVRANGE ZREVRANGEBYLEX
ZREVRANGEBYSCORE ZREVRANK ZSCAN ZSCORE`.split(/\s+/),
);

/** What is completed: the text in `start`..`end` of the input, which starts with `prefix`. */
export interface Target {
  start: number;
  end: number;
  /** What was typed up to the caret, without an opening quote. */
  prefix: string;
  kind: "command" | "subcommand" | "option" | "key";
  /** The names that start with `prefix` (any case); none for a key, which only the server knows. */
  items: string[];
}

interface Token {
  start: number;
  end: number;
}

/** Words of a line: whitespace separates them, quotes keep it. */
function words(line: string): Token[] {
  const out: Token[] = [];
  let start = -1;
  let quote: '"' | "'" | null = null;
  for (let i = 0; i < line.length; i++) {
    const c = line[i];
    if (quote === '"' && c === "\\") i++;
    else if (quote === "'" && c === "\\" && line[i + 1] === "'") i++;
    else if (quote !== null) {
      if (c === quote) quote = null;
    } else if (/\s/.test(c)) {
      if (start >= 0) out.push({ start, end: i });
      start = -1;
    } else {
      if (start < 0) start = i;
      if (c === '"' || c === "'") quote = c;
    }
  }
  if (start >= 0) out.push({ start, end: line.length });
  return out;
}

/**
 * What is completed at `caret` of `text`: the command, its subcommand, the key when that is the
 * first argument, or else an option the line does not have yet. An option needs a first letter that
 * fits: the word is more often a value. `null` elsewhere. Only the caret's line counts.
 */
export function targetAt(
  text: string,
  caret: number,
  docs: readonly CommandDoc[] = [],
): Target | null {
  const lineStart = caret === 0 ? 0 : text.lastIndexOf("\n", caret - 1) + 1;
  const lineEnd = text.indexOf("\n", caret);
  const line = text.slice(lineStart, lineEnd < 0 ? text.length : lineEnd);
  const at = caret - lineStart;
  const all = words(line);
  const index = all.findIndex((w) => w.start <= at && at <= w.end);
  const word = index >= 0 ? all[index] : { start: at, end: at };
  const position = index >= 0 ? index : all.filter((w) => w.end < at).length;
  const typed = line.slice(word.start, at);
  const quoted = /^["']/.test(typed);
  const target = (
    kind: Target["kind"],
    names: readonly string[] = [],
  ): Target => {
    const up = typed.toUpperCase();
    return {
      start: lineStart + word.start,
      end: lineStart + word.end,
      prefix: quoted ? typed.slice(1) : typed,
      kind,
      items: names.filter((n) => n.startsWith(up)).slice(0, CHOICES),
    };
  };
  if (position === 0) {
    if (quoted) return null;
    const names = docs.length > 0 ? docs.map((d) => d.name) : COMMANDS;
    return target("command", names);
  }
  const upper = all.map((w) => line.slice(w.start, w.end).toUpperCase());
  let doc = docs.find((d) => d.name === upper[0]);
  let takesKey = doc?.key || TAKES_KEY.has(upper[0]);
  let first = 1;
  if (doc && doc.subcommands.length > 0) {
    if (position === 1) {
      if (quoted) return null;
      const names = doc.subcommands.map((d) => d.name);
      return target("subcommand", names);
    }
    doc = doc.subcommands.find((d) => d.name === upper[1]);
    takesKey = doc?.key ?? false;
    first = 2;
  }
  if (position === first && takesKey) return target("key");
  if (!doc || quoted || typed === "") return null;
  const used = new Set(upper.filter((_, i) => i !== index));
  const option = target(
    "option",
    doc.options.filter((o) => !used.has(o)),
  );
  return option.items.length > 0 ? option : null;
}

/** What to list while the user types: nothing for a key (a SCAN), or when the word is complete. */
export function suggestAt(
  text: string,
  caret: number,
  docs: readonly CommandDoc[],
): Target | null {
  const target = targetAt(text, caret, docs);
  if (!target || target.items.length === 0) return null;
  if (target.kind === "command" && target.prefix === "") return null;
  const word = text.slice(target.start, target.end).toUpperCase();
  return target.items.length === 1 && target.items[0] === word ? null : target;
}

/** `name` in the case the user is typing: all-lowercase input gets a lowercase name. */
export const inCase = (typed: string, name: string) =>
  typed !== "" && typed === typed.toLowerCase() ? name.toLowerCase() : name;

/** The longest text every candidate starts with. */
export function commonPrefix(items: readonly string[]): string {
  if (items.length === 0) return "";
  let prefix = items[0];
  for (const item of items) {
    while (!item.startsWith(prefix)) prefix = prefix.slice(0, -1);
  }
  return prefix;
}

/** A key name's prefix as a SCAN pattern for everything that starts with it. */
export const prefixPattern = (prefix: string) =>
  `${prefix.replace(/[\\*?[\]]/g, "\\$&")}*`;
