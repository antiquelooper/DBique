import { useCallback } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { formatBytes } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { Card, panelStyle, useLoad } from "../mysql/common";
import { fmtNumber } from "../mysql/format";

/** Database info of a SQLite file: its size and free pages, object counts and PRAGMA settings. */
export function DatabasePanel({ conn, db = "main", host, font }: PanelProps) {
  const t = useT();
  const load = useCallback(
    () => api.sqliteDatabaseInfo(conn.id, db),
    [conn.id, db],
  );
  const { data, error, loading, reload } = useLoad(load);

  const pragmas: [string, string][] = data
    ? [
        ["page_size", fmtNumber(data.pageSize)],
        ["page_count", fmtNumber(data.pageCount)],
        ["freelist_count", fmtNumber(data.freelistCount)],
        ["journal_mode", data.journalMode],
        ["encoding", data.encoding],
        ["user_version", String(data.userVersion)],
        ["auto_vacuum", data.autoVacuum],
      ]
    : [];

  return (
    <div className="my-panel" style={panelStyle(font)}>
      <div className="my-bar">
        <span className="my-title">{db === "main" ? conn.name : db}</span>
        <span className="my-badge">{t("panels.db.badge")}</span>
        <span className="spacer" />
        <button
          type="button"
          className="btn compact ghost"
          disabled={!data}
          onClick={() => data && host.copy(data.path, t("sqlitedb.pathWhat"))}
        >
          {t("sqlitedb.copyPath")}
        </button>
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
      {data && (
        <div className="my-body">
          <div className="my-cards">
            <Card label={t("sqlitedb.file")} sub={data.path}>
              {data.path.split(/[\\/]/).pop()}
            </Card>
            <Card
              label={t("panels.db.cardSize")}
              sub={t("sqlitedb.sizeSub", {
                n: fmtNumber(data.pageCount),
                size: formatBytes(data.pageSize),
              })}
            >
              {formatBytes(data.fileBytes)}
            </Card>
            <Card
              label={t("sqlitedb.free")}
              sub={formatBytes(data.freelistCount * data.pageSize)}
            >
              {fmtNumber(data.freelistCount)}
            </Card>
            <Card label={t("panels.db.cardTables")}>
              {fmtNumber(data.tables)}
            </Card>
            <Card label={t("panels.db.cardViews")}>
              {fmtNumber(data.views)}
            </Card>
            <Card label={t("sqlitedb.indexes")}>{fmtNumber(data.indexes)}</Card>
            <Card label={t("sqlitedb.triggers")}>
              {fmtNumber(data.triggers)}
            </Card>
            <Card label={t("sqlitedb.version")} sub={t("sqlitedb.versionSub")}>
              {data.sqliteVersion}
            </Card>
          </div>
          <section className="my-section">
            <h3>{t("sqlitedb.pragmas")}</h3>
            <table className="my-table">
              <thead>
                <tr>
                  <th>{t("panels.server.colName")}</th>
                  <th>{t("panels.server.colValue")}</th>
                </tr>
              </thead>
              <tbody>
                {pragmas.map(([name, value]) => (
                  <tr key={name}>
                    <td className="mono">{name}</td>
                    <td className="mono">{value}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </section>
        </div>
      )}
    </div>
  );
}
