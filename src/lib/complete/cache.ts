import { api } from "../api";
import type { CommandDoc, MongoSchema, SchemaNames } from "../types";

// Schema names for completion, fetched on first use and kept per connection and
// database. Cleared when the tree refreshes or a statement changed the schema, and after a while,
// since other clients change it too. Names and types only; no row values.

const TTL_MS = 2 * 60_000;
/** Documents sampled per collection for field paths; completion should not wait for 1000. */
const SAMPLE = 100;

type Entry = { at: number; value: Promise<unknown>; refreshing?: boolean };
const store = new Map<string, Entry>();

function cached<T>(
  key: string,
  load: () => Promise<T>,
  ttl = TTL_MS,
): Promise<T> {
  const hit = store.get(key);
  if (hit) {
    // Expired: serve the old names now and reload behind them, one reload at a time.
    if (Date.now() - hit.at >= ttl && !hit.refreshing) {
      hit.refreshing = true;
      load().then(
        (fresh) => {
          // Skip if the entry was cleared or replaced meanwhile.
          if (store.get(key) === hit)
            store.set(key, { at: Date.now(), value: Promise.resolve(fresh) });
        },
        () => {
          hit.refreshing = false; // keep the old names; a later call tries again
        },
      );
    }
    return hit.value as Promise<T>;
  }
  const value = load();
  store.set(key, { at: Date.now(), value });
  // A failure (no connection yet) must not stick: the next keystroke tries again.
  value.catch(() => {
    if (store.get(key)?.value === value) store.delete(key);
  });
  return value;
}

// Keys are `<connId>\0<db>\0<what>`; the list of databases has an empty `db`.
const keyOf = (connId: string, db: string, what: string) =>
  `${connId}\0${db}\0${what}`;

/** MySQL, SQLite and PostgreSQL: the tables, views and column types of a database. */
export const tablesOf = (connId: string, db: string) =>
  cached<SchemaNames>(keyOf(connId, db, "tables"), () =>
    api.schemaNames(connId, db),
  );

/** MySQL, SQLite or MongoDB databases. */
export const databasesOf = (connId: string) =>
  cached(keyOf(connId, "", "databases"), async () =>
    (await api.listObjects(connId, [])).map((n) => n.name),
  );

/** MongoDB collection names of a database. */
export const collectionsOf = (connId: string, db: string) =>
  cached(keyOf(connId, db, "collections"), async () =>
    (await api.listObjects(connId, [db])).map((n) => n.name),
  );

/** MongoDB: field paths and types of a collection, from a small sample. */
export const fieldsOf = (connId: string, db: string, collection: string) =>
  cached<MongoSchema>(keyOf(connId, db, `fields\0${collection}`), () =>
    api.mongoSchemaAnalysis(connId, db, collection, SAMPLE),
  );

/** Redis: the server's commands. They do not expire: only another server has others. */
export const commandDocsOf = (connId: string) =>
  cached<CommandDoc[]>(
    keyOf(connId, "", "commands"),
    () => api.redisCommandDocs(connId),
    Number.POSITIVE_INFINITY,
  );

/** Forgets what is cached for a connection, for one database of it, or (no arguments) for everything. */
export function invalidateSchema(connId?: string, db?: string) {
  if (connId === undefined) {
    store.clear();
    return;
  }
  const prefix = db === undefined ? `${connId}\0` : `${connId}\0${db}\0`;
  for (const key of store.keys()) {
    if (key.startsWith(prefix)) store.delete(key);
  }
}
