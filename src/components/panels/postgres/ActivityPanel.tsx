import { useCallback, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { locale, useT } from "../../../lib/i18n";
import { confirmAction } from "../../../lib/protect";
import type { PgBackend } from "../../../lib/types";
import { formatSeconds, toAppError } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { AutoRefreshControl, useAutoRefresh } from "../autoRefresh";
import { panelStyle, Toggle, useLoad } from "../mysql/common";
import { fmtNumber } from "../mysql/format";
import { isClient, startText } from "./serverFormat";

/** Activity: `pg_stat_activity` with refresh, filter, cancel query and terminate. */
export function ActivityPanel({ conn, active, host, font }: PanelProps) {
  const t = useT();
  const load = useCallback(() => api.postgresActivity(conn.id), [conn.id]);
  const auto = useAutoRefresh(false);
  const { data, error, loading, reload } = useLoad(load, {
    active,
    ms: auto.ms,
  });
  const [hideIdle, setHideIdle] = useState(false);

  const rows = (data?.rows ?? []).filter(
    (b) => !hideIdle || b.state !== "idle",
  );

  // Why the buttons are off, or null: only client connections can be cancelled or ended, and
  // not this app's own.
  const whyNot = (b: PgBackend) =>
    b.own
      ? t("pgserver.own")
      : !isClient(b)
        ? t("pgserver.serverProcess")
        : conn.readOnly
          ? t("conn.badge.roTitle")
          : null;

  const kill = async (b: PgBackend, terminate: boolean) => {
    const vars = { pid: b.pid, user: b.user ?? "" };
    const title = t(terminate ? "pgserver.terminate" : "pgserver.cancel");
    const ok = await confirmAction(host, conn, {
      title,
      message: t(
        terminate ? "pgserver.terminateText" : "pgserver.cancelText",
        vars,
      ),
      confirmLabel: title,
    });
    if (!ok) return;
    try {
      await api.postgresKill(conn.id, b.pid, terminate);
      host.notify(
        t(terminate ? "pgserver.terminated" : "pgserver.cancelled", {
          pid: b.pid,
        }),
      );
      await reload();
    } catch (e) {
      host.notify(
        t("panels.proc.killFailed", { error: toAppError(e).message }),
        "error",
      );
    }
  };

  return (
    <div className="my-panel" style={panelStyle(font)}>
      <div className="my-bar">
        <span className="my-title">{t("pgserver.activity")}</span>
        {data && (
          <span className="my-badge">
            {t("panels.proc.badge", {
              shown: fmtNumber(rows.length),
              total: fmtNumber(data.rows.length),
            })}
          </span>
        )}
        <span className="spacer" />
        <Toggle checked={hideIdle} onChange={setHideIdle}>
          {t("pgserver.hideIdle")}
        </Toggle>
        <AutoRefreshControl auto={auto} />
        <button
          type="button"
          className="btn compact ghost"
          disabled={loading}
          onClick={() => void reload()}
        >
          {t("common.refresh")}
        </button>
      </div>
      {error && <ErrorBox error={error} />}
      {data?.truncated && (
        <p className="my-note warn" style={{ padding: "0 12px" }}>
          {t("pgserver.activityTruncated", { n: data.rows.length })}
        </p>
      )}
      {data && (
        <table className="my-table">
          <thead>
            <tr>
              {/* First, so the buttons stay in view however wide the rest grows. */}
              <th className="actions" />
              <th>PID</th>
              <th>{t("panels.proc.colUser")}</th>
              <th>{t("pgserver.colDatabase")}</th>
              <th>{t("pgserver.colApp")}</th>
              <th>{t("pgserver.colClient")}</th>
              <th>{t("panels.proc.colState")}</th>
              <th>{t("pgserver.colWait")}</th>
              <th>{t("pgserver.colStarted")}</th>
              <th>{t("panels.proc.colTime")}</th>
              <th>{t("pgserver.colQuery")}</th>
              <th className="actions" />
            </tr>
          </thead>
          <tbody>
            {rows.map((b) => {
              const why = whyNot(b);
              return (
                <tr key={b.pid} className={b.own ? "own" : undefined}>
                  <td className="actions">
                    <button
                      type="button"
                      className="btn compact ghost"
                      disabled={why !== null}
                      title={why ?? t("pgserver.cancelTitle", { pid: b.pid })}
                      onClick={() => void kill(b, false)}
                    >
                      {t("pgserver.cancel")}
                    </button>
                    <button
                      type="button"
                      className="btn compact ghost"
                      disabled={why !== null}
                      title={
                        why ?? t("pgserver.terminateTitle", { pid: b.pid })
                      }
                      onClick={() => void kill(b, true)}
                    >
                      {t("pgserver.terminate")}
                    </button>
                  </td>
                  <td className="mono num">{b.pid}</td>
                  <td>{b.user}</td>
                  <td>{b.database}</td>
                  {/* The server's own processes have no application name: show what they are. */}
                  <td>{b.app || (isClient(b) ? "" : b.kind)}</td>
                  <td className="mono">{b.client}</td>
                  <td className="clip" title={b.state ?? undefined}>
                    {b.state}
                  </td>
                  <td className="clip" title={b.wait ?? undefined}>
                    {b.wait}
                  </td>
                  <td
                    className="num"
                    title={
                      b.queryStart === null
                        ? undefined
                        : new Date(b.queryStart).toLocaleString(locale())
                    }
                  >
                    {b.queryStart === null
                      ? ""
                      : startText(b.queryStart, Date.now(), locale())}
                  </td>
                  <td className="num">
                    {b.seconds === null ? "" : formatSeconds(b.seconds)}
                  </td>
                  <td className="mono info" title={b.query ?? undefined}>
                    {b.query}
                  </td>
                  <td className="actions">
                    <button
                      type="button"
                      className="btn compact ghost"
                      disabled={!b.query}
                      title={t("panels.proc.copyTitle")}
                      onClick={() =>
                        host.copy(b.query ?? "", t("panels.proc.queryWhat"))
                      }
                    >
                      {t("common.copy")}
                    </button>
                  </td>
                </tr>
              );
            })}
            {rows.length === 0 && (
              <tr>
                <td className="empty" colSpan={12}>
                  {t("pgserver.none")}
                </td>
              </tr>
            )}
          </tbody>
        </table>
      )}
    </div>
  );
}
