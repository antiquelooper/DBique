import { api } from "./api";
import type { Host } from "./host";
import { t } from "./i18n";
import { isKeyName } from "./redisCli/reply";
import type { Connection } from "./types";
import { redisDb, toAppError } from "./util";

/**
 * Double-clicking a name that may be a key (a cell of a grid, a string in the CLI's transcript):
 * opens the key in the preview tab when the database has it, else says it is not one.
 */
export async function openKeyNamed(
  conn: Connection,
  tabDb: string | undefined,
  name: unknown,
  host: Host,
) {
  if (!isKeyName(name)) return;
  const db = redisDb(conn, tabDb);
  try {
    const info = await api.redisKeyInfo(conn.id, db, name);
    host.openKey(conn.id, db, name, info.type, { preview: true });
  } catch (e) {
    const err = toAppError(e);
    if (err.kind === "notFound")
      host.notify(t("rediscli.notKey", { name, db }));
    else host.notify(err.message, "error");
  }
}
