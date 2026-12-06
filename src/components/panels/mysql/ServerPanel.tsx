import { useCallback, useMemo, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { ErrorBox } from "../../Modal";
import { AutoRefreshControl, useAutoRefresh } from "../autoRefresh";
import {
  Card,
  panelStyle,
  SearchBox,
  useLoad,
  useOnShow,
  usePoll,
} from "./common";
import { fmtBytes, fmtDuration, fmtNumber } from "./format";

type Scope = "status" | "variables";

/** Server info: version, key status, and every global status and variable. */
export function ServerPanel({ conn, active, font }: PanelProps) {
  const t = useT();
  const load = useCallback(() => api.mysqlServerInfo(conn.id), [conn.id]);
  const { data, error, loading, reload } = useLoad(load);
  // Server status polls by default.
  const auto = useAutoRefresh(true);
  usePoll(reload, auto.secs * 1000, active && auto.on);
  useOnShow(active, reload);
  const [scope, setScope] = useState<Scope>("status");
  const [filter, setFilter] = useState("");

  const status = useMemo(
    () => new Map(data?.status.map((p) => [p.name, p.value])),
    [data],
  );
  const num = (name: string) => {
    const n = Number(status.get(name));
    return status.has(name) && Number.isFinite(n) ? n : null;
  };
  const poolTotal = num("Innodb_buffer_pool_pages_total");
  const poolFree = num("Innodb_buffer_pool_pages_free");
  const poolUsed =
    poolTotal && poolFree !== null
      ? ((poolTotal - poolFree) / poolTotal) * 100
      : null;
  const uptime = num("Uptime");

  const needle = filter.trim().toLowerCase();
  const rows = (data?.[scope] ?? []).filter(
    (p) =>
      !needle ||
      p.name.toLowerCase().includes(needle) ||
      p.value.toLowerCase().includes(needle),
  );

  return (
    <div className="my-panel" style={panelStyle(font)}>
      <div className="my-bar">
        <span className="my-title">{t("panels.server.title")}</span>
        <span className="spacer" />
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
      {data && (
        <div className="my-body">
          <div className="my-cards">
            <Card
              label={t("panels.server.version")}
              sub={data.versionComment || undefined}
            >
              {data.version}
            </Card>
            <Card label={t("panels.server.uptime")}>
              {uptime === null ? "–" : fmtDuration(uptime)}
            </Card>
            <Card label={t("panels.server.threads")}>
              {fmtNumber(num("Threads_connected"))} /{" "}
              {fmtNumber(num("Threads_running"))}
            </Card>
            <Card label={t("panels.server.questions")}>
              {fmtNumber(num("Questions"))}
            </Card>
            <Card label={t("panels.server.slowQueries")}>
              {fmtNumber(num("Slow_queries"))}
            </Card>
            <Card label={t("panels.server.connections")}>
              {fmtNumber(num("Connections"))}
            </Card>
            <Card label={t("panels.server.traffic")}>
              {fmtBytes(num("Bytes_received"))} / {fmtBytes(num("Bytes_sent"))}
            </Card>
            <Card
              label={t("panels.server.pool")}
              sub={
                poolTotal === null
                  ? undefined
                  : t("panels.server.poolSub", {
                      used: fmtNumber(poolTotal - (poolFree ?? 0)),
                      total: fmtNumber(poolTotal),
                    })
              }
            >
              {poolUsed === null ? "–" : `${poolUsed.toFixed(1)}%`}
            </Card>
          </div>
          <section className="my-section">
            <div className="my-bar" style={{ position: "static" }}>
              {(["status", "variables"] as const).map((s) => (
                <button
                  key={s}
                  type="button"
                  className="btn compact toggle"
                  aria-pressed={scope === s}
                  onClick={() => setScope(s)}
                >
                  {t(
                    s === "status"
                      ? "panels.server.statusCount"
                      : "panels.server.variablesCount",
                    { n: fmtNumber(data[s].length) },
                  )}
                </button>
              ))}
              <span className="spacer" />
              <SearchBox
                value={filter}
                onChange={setFilter}
                label={t("panels.server.search")}
              />
            </div>
            {data.truncated && (
              <p className="my-note warn">{t("panels.server.truncated")}</p>
            )}
            <table className="my-table">
              <thead>
                <tr>
                  <th>{t("panels.server.colName")}</th>
                  <th>{t("panels.server.colValue")}</th>
                </tr>
              </thead>
              <tbody>
                {rows.map((p) => (
                  <tr key={p.name}>
                    <td className="mono">{p.name}</td>
                    <td className="mono">{p.value}</td>
                  </tr>
                ))}
                {rows.length === 0 && (
                  <tr>
                    <td className="empty" colSpan={2}>
                      {t("panels.server.noMatch")}
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </section>
        </div>
      )}
    </div>
  );
}
