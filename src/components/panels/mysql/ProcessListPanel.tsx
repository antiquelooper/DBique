import { useCallback, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { confirmAction } from "../../../lib/protect";
import type { Process } from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { AutoRefreshControl, useAutoRefresh } from "../autoRefresh";
import { panelStyle, Toggle, useLoad, useOnShow, usePoll } from "./common";
import { fmtNumber } from "./format";

/** Process list: SHOW FULL PROCESSLIST with refresh, filter and KILL. */
export function ProcessListPanel({ conn, active, host, font }: PanelProps) {
  const t = useT();
  const load = useCallback(() => api.mysqlProcesslist(conn.id), [conn.id]);
  const { data, error, loading, reload } = useLoad(load);
  const auto = useAutoRefresh(false);
  const [hideSleeping, setHideSleeping] = useState(false);
  usePoll(reload, auto.secs * 1000, active && auto.on);
  useOnShow(active, reload);

  const rows = (data?.rows ?? []).filter(
    (p) => !hideSleeping || p.command !== "Sleep",
  );

  const kill = async (p: Process, connection: boolean) => {
    const vars = { id: p.id, user: p.user, host: p.host };
    const ok = await confirmAction(host, conn, {
      title: t(
        connection ? "panels.proc.killConnTitle" : "panels.proc.killQueryTitle",
      ),
      message: t(
        connection ? "panels.proc.killConnText" : "panels.proc.killQueryText",
        vars,
      ),
      confirmLabel: t(
        connection ? "panels.proc.killConnTitle" : "panels.proc.killQueryTitle",
      ),
    });
    if (!ok) return;
    try {
      await api.mysqlKill(conn.id, p.id, connection);
      host.notify(
        t(connection ? "panels.proc.killedConn" : "panels.proc.killedQuery", {
          id: p.id,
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
        <span className="my-title">{t("panels.proc.title")}</span>
        {data && (
          <span className="my-badge">
            {t("panels.proc.badge", {
              shown: fmtNumber(rows.length),
              total: fmtNumber(data.rows.length),
            })}
          </span>
        )}
        <span className="spacer" />
        <Toggle checked={hideSleeping} onChange={setHideSleeping}>
          {t("panels.proc.hideSleeping")}
        </Toggle>
        <AutoRefreshControl auto={auto} />
        <button
          type="button"
          className="btn compact"
          disabled={loading}
          onClick={() => void reload()}
        >
          {t("common.refresh")}
        </button>
      </div>
      {error && <ErrorBox error={error} />}
      {data?.truncated && (
        <p className="my-note warn" style={{ padding: "0 12px" }}>
          {t("panels.proc.truncated", { n: data.rows.length })}
        </p>
      )}
      {data && (
        <table className="my-table">
          <thead>
            <tr>
              <th>Id</th>
              <th>{t("panels.proc.colUser")}</th>
              <th>{t("panels.proc.colHost")}</th>
              <th>DB</th>
              <th>{t("panels.proc.colCommand")}</th>
              <th>{t("panels.proc.colTime")}</th>
              <th>{t("panels.proc.colState")}</th>
              <th>{t("panels.proc.colInfo")}</th>
              <th className="actions" />
            </tr>
          </thead>
          <tbody>
            {rows.map((p) => {
              const own = p.id === data.ownId;
              return (
                <tr key={p.id} className={own ? "own" : undefined}>
                  <td className="mono num">{p.id}</td>
                  <td>{p.user}</td>
                  <td className="mono">{p.host}</td>
                  <td>{p.db}</td>
                  <td>{p.command}</td>
                  <td className="num">{t("panels.unit.s", { n: p.time })}</td>
                  <td className="clip" title={p.state ?? undefined}>
                    {p.state}
                  </td>
                  <td className="mono info" title={p.info ?? undefined}>
                    {p.info}
                  </td>
                  <td className="actions">
                    <button
                      type="button"
                      className="btn compact"
                      disabled={own}
                      title={
                        own
                          ? t("panels.proc.own")
                          : t("panels.proc.killTitle", { id: p.id })
                      }
                      onClick={() => void kill(p, false)}
                    >
                      {t("panels.proc.kill")}
                    </button>
                    <button
                      type="button"
                      className="btn compact"
                      disabled={own}
                      title={
                        own
                          ? t("panels.proc.own")
                          : t("panels.proc.disconnectTitle", { id: p.id })
                      }
                      onClick={() => void kill(p, true)}
                    >
                      {t("panels.proc.disconnect")}
                    </button>
                    <button
                      type="button"
                      className="btn compact"
                      disabled={!p.info}
                      title={t("panels.proc.copyTitle")}
                      onClick={() =>
                        host.copy(p.info ?? "", t("panels.proc.queryWhat"))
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
                <td className="empty" colSpan={9}>
                  {t("panels.proc.none")}
                </td>
              </tr>
            )}
          </tbody>
        </table>
      )}
    </div>
  );
}
