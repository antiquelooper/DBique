import { createElement, Fragment } from "react";
import { api } from "./api";
import type { ConfirmOptions, Host } from "./host";
import { t } from "./i18n";
import type { Connection } from "./types";

// Production protection. Callers ask before they write; read-only connections are
// refused by the backend whatever the frontend does, so nothing here guards them.

/** One short line of a statement for a confirmation. */
const excerpt = (text: string) => {
  const line = text.trim().replace(/\s+/g, " ");
  return line.length > 160 ? `${line.slice(0, 160)}…` : line;
};

/** Excerpts shown in the dialog; the rest of the writes are only counted. */
const SHOWN = 3;

/**
 * Before running `statements`: a production connection asks first when one of them writes, and
 * the dialog shows the writes (not the reads in front of them). True = go ahead. Other
 * connections never ask, and never call the backend.
 */
export async function confirmWrite(
  host: Host,
  conn: Connection,
  statements: string[],
): Promise<boolean> {
  if (!conn.production) return true;
  // A statement that cannot be classified counts as a write: ask.
  const classify = (text: string) =>
    api.classifyWrite(conn.kind, text).catch(() => true);
  // One call for the whole script; only a script that writes is classified statement by statement.
  if (!(await classify(statements.join(";\n")))) return true;
  const flags = await Promise.all(statements.map(classify));
  const writes = statements.filter((_, i) => flags[i]);
  if (writes.length === 0) return true;
  const more = writes.length - SHOWN;
  const what = writes.slice(0, SHOWN).map(excerpt).join(" ; ");
  return host.confirm({
    title: t("conn.write.title", { name: conn.name }),
    message: t("conn.write.message", {
      name: conn.name,
      what: more > 0 ? `${what} ${t("conn.write.more", { n: more })}` : what,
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

/** The red line a write's own dialog leads with on a production connection; null elsewhere. */
export function productionNote(conn: Connection) {
  if (!conn.production) return null;
  return createElement(
    "strong",
    { className: "danger", style: { display: "block", marginBottom: 8 } },
    t("conn.write.warning", { name: conn.name }),
  );
}

/**
 * A write's own confirmation (drop, rename, kill…). On a production connection the same dialog
 * carries the warning and a red button, so the user answers one dialog, not two.
 */
export function confirmAction(
  host: Host,
  conn: Connection,
  opts: ConfirmOptions,
): Promise<boolean> {
  const note = productionNote(conn);
  if (!note) return host.confirm(opts);
  return host.confirm({
    ...opts,
    message: createElement(Fragment, null, note, opts.message),
    danger: true,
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
