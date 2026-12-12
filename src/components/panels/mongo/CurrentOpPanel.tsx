import { useCallback, useMemo, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { confirmAction } from "../../../lib/protect";
import type { MongoOp } from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { AutoRefreshControl, useAutoRefresh } from "../autoRefresh";
import { PanelBar, useLoad } from "./common";

/** currentOp with a kill button per operation. Polls only while the tab is shown, and only when switched on. */
export function CurrentOpPanel({ conn, active, host }: PanelProps) {
  const t = useT();
  const [all, setAll] = useState(false);
  const auto = useAutoRefresh(false);
  const load = useCallback(
    () => api.mongoCurrentOp(conn.id, all),
    [conn.id, all],
  );
  const { data, error, loading, reload } = useLoad(load, active, auto.ms);
  // Longest running first.
  const ops = useMemo(
    () =>
      [...(data?.ops ?? [])].sort(
        (a, b) => (b.secsRunning ?? -1) - (a.secsRunning ?? -1),
      ),
    [data],
  );

  const kill = async (op: MongoOp) => {
    const what = op.ns
      ? t("mongo.op.whatOn", {
          op: op.op || t("mongo.op.fallback"),
          ns: op.ns,
        })
      : op.op || t("mongo.op.fallback");
    const ok = await confirmAction(host, conn, {
      title: t("mongo.op.killTitle"),
      message: t("mongo.op.killText", { opid: String(op.opid), what }),
      confirmLabel: t("mongo.op.kill"),
    });
    if (!ok) return;
    try {
      await api.mongoKillOp(conn.id, op.opid);
      host.notify(t("mongo.op.sent", { opid: String(op.opid) }));
      reload();
    } catch (e) {
      host.notify(toAppError(e).message, "error");
    }
  };

  return (
    <div className="mp">
      <PanelBar
        title={t("mongo.menu.currentOps")}
        loading={loading}
        onRefresh={reload}
      >
        <label>
          <input
            type="checkbox"
            checked={all}
            onChange={(e) => setAll(e.target.checked)}
          />
          {t("mongo.op.includeAll")}
        </label>
        <AutoRefreshControl auto={auto} />
      </PanelBar>
      <div className="mp-body">
        {error && <ErrorBox error={error} />}
        {data?.truncated && (
          <p className="mp-note warn">
            {t("mongo.op.truncated", { n: ops.length })}
          </p>
        )}
        {data && ops.length === 0 && (
          <p className="mp-note">{t("mongo.op.none")}</p>
        )}
        {ops.length > 0 && (
          <table className="mp-table">
            <thead>
              <tr>
                <th className="num">ID</th>
                <th>{t("mongo.op.colOp")}</th>
                <th>{t("mongo.op.colNamespace")}</th>
                <th className="num">{t("mongo.op.colRunning")}</th>
                <th>{t("mongo.op.colClient")}</th>
                <th>{t("mongo.op.colDescription")}</th>
                <th>{t("mongo.op.colCommand")}</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {ops.map((op) => (
                <tr key={String(op.opid)}>
                  <td className="num">{String(op.opid)}</td>
                  <td>
                    {op.op}
                    {!op.active && (
                      <span className="muted"> {t("mongo.op.idle")}</span>
                    )}
                    {op.waitingForLock && (
                      <span className="warn"> {t("mongo.op.waiting")}</span>
                    )}
                  </td>
                  <td className="nowrap">{op.ns}</td>
                  <td className="num">
                    {op.secsRunning === null
                      ? "–"
                      : t("mongo.server.seconds", { n: op.secsRunning })}
                  </td>
                  <td className="nowrap">{op.client ?? ""}</td>
                  <td className="wrap">{op.appName ?? op.desc ?? ""}</td>
                  <td className="mono wrap">
                    {op.command ?? op.planSummary ?? ""}
                  </td>
                  <td className="actions">
                    <button
                      type="button"
                      className="btn compact ghost"
                      onClick={() => host.copy(op.raw, t("mongo.op.copyWhat"))}
                    >
                      {t("mongo.op.copyJson")}
                    </button>{" "}
                    <button
                      type="button"
                      className="btn compact danger"
                      onClick={() => kill(op)}
                    >
                      {t("mongo.op.kill")}
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}
