import { useCallback, useMemo, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { formatBytes, formatSeconds } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { AutoRefreshControl, useAutoRefresh } from "../autoRefresh";
import { Card, panelStyle, SearchBox, useLoad } from "../mysql/common";
import { fmtNumber } from "../mysql/format";
import { settingHaystack, settingText } from "./serverFormat";

type Scope = "settings" | "databases";

/** Settings with a card of their own; the rest are in the table. */
const KEY_SETTINGS = [
  "shared_buffers",
  "work_mem",
  "maintenance_work_mem",
  "effective_cache_size",
];

/**
 * Server info: version, uptime, connections, key settings and every setting, polled; the database
 * sizes read the disk, so they load when the Databases view is shown and on Refresh, never on the timer.
 */
export function ServerPanel({ conn, active, font }: PanelProps) {
  const t = useT();
  const load = useCallback(() => api.postgresServerInfo(conn.id), [conn.id]);
  // Server status polls by default, like MySQL's.
  const auto = useAutoRefresh(true);
  const { data, error, loading, reload } = useLoad(load, {
    active,
    ms: auto.ms,
  });
  const [scope, setScope] = useState<Scope>("settings");
  const [filter, setFilter] = useState("");
  const loadSizes = useCallback(
    () =>
      scope === "databases"
        ? api.postgresDatabaseSizes(conn.id)
        : Promise.resolve(null),
    [conn.id, scope],
  );
  const sizes = useLoad(loadSizes);

  const byName = useMemo(
    () => new Map(data?.settings.map((s) => [s.name, s])),
    [data],
  );
  const maxConnections = byName.get("max_connections")?.value;
  const totalSize = sizes.data?.items.reduce((n, d) => n + (d.size ?? 0), 0);

  const needle = filter.trim().toLowerCase();
  const settings = (data?.settings ?? []).filter(
    (s) => !needle || settingHaystack(s).includes(needle),
  );
  const databases = (sizes.data?.items ?? []).filter(
    (d) => !needle || d.name.toLowerCase().includes(needle),
  );

  return (
    <div className="my-panel" style={panelStyle(font)}>
      <div className="my-bar">
        <span className="my-title">{t("panels.server.title")}</span>
        <span className="spacer" />
        <AutoRefreshControl auto={auto} />
        <button
          type="button"
          className="btn compact ghost"
          disabled={loading || sizes.loading}
          onClick={() => {
            void reload();
            void sizes.reload();
          }}
        >
          {t("common.refresh")}
        </button>
      </div>
      {error && <ErrorBox error={error} />}
      {sizes.error && <ErrorBox error={sizes.error} />}
      {data && (
        <div className="my-body">
          <div className="my-cards">
            <Card label={t("panels.server.version")} sub={data.version}>
              {data.serverVersion}
            </Card>
            <Card label={t("panels.server.uptime")}>
              {formatSeconds(data.uptimeSeconds)}
            </Card>
            <Card label={t("pgserver.connections")}>
              {fmtNumber(data.connections)} / {maxConnections ?? "–"}
            </Card>
            <Card
              label={t("pgserver.databases")}
              sub={
                totalSize === undefined
                  ? undefined
                  : t("pgserver.totalSize", { size: formatBytes(totalSize) })
              }
            >
              {fmtNumber(data.databaseCount)}
            </Card>
            {KEY_SETTINGS.map((name) => {
              const s = byName.get(name);
              return (
                s && (
                  <Card key={name} label={name}>
                    {settingText(s)}
                  </Card>
                )
              );
            })}
          </div>
          <section className="my-section">
            <div className="my-bar" style={{ position: "static" }}>
              {(["settings", "databases"] as const).map((s) => (
                <button
                  key={s}
                  type="button"
                  className="btn compact toggle ghost"
                  aria-pressed={scope === s}
                  onClick={() => setScope(s)}
                >
                  {t(
                    s === "settings"
                      ? "pgserver.settingsCount"
                      : "pgserver.databasesCount",
                    {
                      n: fmtNumber(
                        s === "settings"
                          ? data.settings.length
                          : data.databaseCount,
                      ),
                    },
                  )}
                </button>
              ))}
              <span className="spacer" />
              <SearchBox
                value={filter}
                onChange={setFilter}
                label={t("pgserver.search")}
              />
            </div>
            {scope === "settings" && data.truncated && (
              <p className="my-note warn">{t("pgserver.truncated")}</p>
            )}
            {scope === "databases" && sizes.data?.truncated && (
              <p className="my-note warn">{t("pgserver.databasesTruncated")}</p>
            )}
            <table className="my-table">
              {scope === "settings" ? (
                <>
                  <thead>
                    <tr>
                      <th>{t("panels.server.colName")}</th>
                      <th>{t("panels.server.colValue")}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {settings.map((s) => (
                      <tr key={s.name}>
                        <td className="mono">{s.name}</td>
                        <td className="mono">{settingText(s)}</td>
                      </tr>
                    ))}
                    {settings.length === 0 && (
                      <tr>
                        <td className="empty" colSpan={2}>
                          {t("panels.server.noMatch")}
                        </td>
                      </tr>
                    )}
                  </tbody>
                </>
              ) : (
                <>
                  <thead>
                    <tr>
                      <th>{t("panels.server.colName")}</th>
                      <th className="num">{t("pgserver.colSize")}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {databases.map((d) => (
                      <tr key={d.name}>
                        <td className="mono">{d.name}</td>
                        <td
                          className="mono num"
                          title={
                            d.size === null ? t("pgserver.noAccess") : undefined
                          }
                        >
                          {formatBytes(d.size)}
                        </td>
                      </tr>
                    ))}
                    {databases.length === 0 && (
                      <tr>
                        <td className="empty" colSpan={2}>
                          {sizes.data
                            ? t("panels.server.noMatch")
                            : t("common.loading")}
                        </td>
                      </tr>
                    )}
                  </tbody>
                </>
              )}
            </table>
          </section>
        </div>
      )}
    </div>
  );
}
