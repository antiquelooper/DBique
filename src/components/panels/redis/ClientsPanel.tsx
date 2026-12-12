import { useCallback, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { confirmAction } from "../../../lib/protect";
import type { AppError, ClientInfo, ClientsPage } from "../../../lib/types";
import { formatSeconds, toAppError } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { AutoRefreshControl, useAutoRefresh } from "../autoRefresh";
import { PanelRoot, usePoll } from "./common";

/** CLIENT LIST with CLIENT KILL. */
export function ClientsPanel({ conn, active, host, font }: PanelProps) {
  const t = useT();
  const [page, setPage] = useState<ClientsPage | null>(null);
  const [error, setError] = useState<AppError | null>(null);

  const load = useCallback(async () => {
    try {
      setPage(await api.redisClients(conn.id));
      setError(null);
    } catch (e) {
      setError(toAppError(e));
    }
  }, [conn.id]);
  const auto = useAutoRefresh(false);
  usePoll(active, auto.ms, load);

  const kill = async (c: ClientInfo) => {
    const own = c.id === page?.currentId;
    const ok = await confirmAction(host, conn, {
      title: t("panels.clients.killTitle"),
      message: t(
        c.name ? "panels.clients.killTextNamed" : "panels.clients.killText",
        {
          id: c.id,
          addr: c.addr,
          name: c.name,
          note: t(own ? "panels.clients.killOwn" : "panels.clients.killOther"),
        },
      ),
      confirmLabel: t("panels.clients.disconnect"),
    });
    if (!ok) return;
    try {
      const closed = await api.redisClientKill(conn.id, c.id);
      host.notify(
        t(closed > 0 ? "panels.clients.closed" : "panels.clients.gone", {
          id: c.id,
        }),
      );
      await load();
    } catch (e) {
      setError(toAppError(e));
    }
  };

  return (
    <PanelRoot font={font}>
      <div className="rp-bar">
        <button type="button" className="btn ghost" onClick={load}>
          {t("common.refresh")}
        </button>
        <AutoRefreshControl auto={auto} />
        {page && (
          <span className="rp-note">
            {t(
              page.clients.length === 1
                ? "panels.clients.countOne"
                : "panels.clients.countMany",
              { n: page.clients.length },
            )}
            {page.truncated && ` ${t("panels.clients.truncated")}`}
          </span>
        )}
      </div>
      {error && <ErrorBox error={error} />}
      {page && (
        <table className="rp-table">
          <thead>
            <tr>
              <th className="num">ID</th>
              <th>{t("panels.clients.colAddress")}</th>
              <th>{t("panels.clients.colName")}</th>
              <th>{t("panels.clients.colUser")}</th>
              <th className="num">{t("panels.clients.colAge")}</th>
              <th className="num">{t("panels.clients.colIdle")}</th>
              <th className="num">DB</th>
              <th>{t("panels.clients.colLastCommand")}</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {page.clients.map((c) => (
              <tr key={c.id}>
                <td className="num">{c.id}</td>
                <td className="mono">
                  {c.addr}
                  {c.id === page.currentId && " (DBique)"}
                </td>
                <td className="mono">{c.name}</td>
                <td className="mono">{c.user}</td>
                <td className="num">{formatSeconds(c.ageSecs)}</td>
                <td className="num">{formatSeconds(c.idleSecs)}</td>
                <td className="num">{c.db}</td>
                <td className="mono">{c.cmd}</td>
                <td>
                  <button
                    type="button"
                    className="btn compact danger"
                    onClick={() => kill(c)}
                  >
                    {t("panels.clients.kill")}
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </PanelRoot>
  );
}
