import { api } from "./api";
import type { Host } from "./host";
import { t } from "./i18n";
import type { Connection } from "./types";

// Production protection. Callers ask before they write; read-only connections are
// refused by the backend whatever the frontend does, so nothing here guards them.

/** One short line of a statement for a confirmation. */
const excerpt = (text: string) => {
  const line = text.trim().replace(/\s+/g, " ");
  return line.length > 160 ? `${line.slice(0, 160)}…` : line;
};

/**
 * Before running `query`: a production connection asks first when the statement writes.
 * True = go ahead. Other connections never ask, and never call the backend.
 */
export async function confirmWrite(
  host: Host,
  conn: Connection,
  query: string,
): Promise<boolean> {
  if (!conn.production) return true;
  // When the text cannot be classified, ask.
  const writes = await api.classifyWrite(conn.kind, query).catch(() => true);
  if (!writes) return true;
  return host.confirm({
    title: t("conn.write.title", { name: conn.name }),
    message: t("conn.write.message", {
      name: conn.name,
      what: excerpt(query),
    }),
    confirmLabel: t("conn.write.run"),
  });
}

/**
 * Before an app action that writes without a query text (applying edited cells, a table
 * change, a sync script): a production connection asks first. `what` says what happens.
 */
export function confirmProduction(
  host: Host,
  conn: Connection,
  what: string,
): Promise<boolean> {
  if (!conn.production) return Promise.resolve(true);
  return host.confirm({
    title: t("conn.write.title", { name: conn.name }),
    message: t("conn.write.actionMessage", { name: conn.name, what }),
    confirmLabel: t("conn.write.apply"),
  });
}

/** Opening the Monitor panel: refused on production, a warning everywhere else. */
export async function confirmMonitor(
  host: Host,
  conn: Connection,
): Promise<boolean> {
  if (conn.production) {
    host.notify(t("conn.monitor.refused", { name: conn.name }), "error");
    return false;
  }
  return host.confirm({
    title: t("conn.monitor.title", { name: conn.name }),
    message: t("conn.monitor.message"),
    confirmLabel: t("conn.monitor.open"),
    danger: false,
  });
}
