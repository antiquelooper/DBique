import { useCallback, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { confirmAction } from "../../../lib/protect";
import { toAppError } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { panelStyle, SearchBox, useLoad } from "../mysql/common";

/** Extensions of one database: the installed ones, and the ones the server offers. */
export function ExtensionsPanel({ conn, db, host, font }: PanelProps) {
  const t = useT();
  const database = db ?? "";
  const load = useCallback(
    () => api.postgresExtensions(conn.id, database),
    [conn.id, database],
  );
  const { data, error, loading, reload } = useLoad(load);
  const [filter, setFilter] = useState("");
  const needle = filter.trim().toLowerCase();
  const matches = (name: string, text?: string | null) =>
    !needle || `${name} ${text ?? ""}`.toLowerCase().includes(needle);

  const fail = (what: string, e: unknown) =>
    host.notify(`${what}: ${toAppError(e).message}`, "error");

  const create = async (name: string) => {
    try {
      const schemas = await api.listObjects(conn.id, [database], null);
      const values = await host.prompt({
        title: t("pgroles.extCreateTitle", { name }),
        fields: [
          {
            name: "schema",
            label: t("pgroles.extSchema"),
            type: "select",
            options: [
              { value: "", label: t("pgroles.extDefaultSchema") },
              ...schemas.map((s) => ({ value: s.name, label: s.name })),
            ],
          },
        ],
        submitLabel: t("pgroles.extCreateConfirm"),
      });
      if (!values) return;
      // Only a production connection asks: the dialog before this one was the question.
      if (
        conn.production &&
        !(await confirmAction(host, conn, {
          title: t("pgroles.extCreateTitle", { name }),
          message: t("pgroles.extProduction", { name, db: database }),
          confirmLabel: t("pgroles.extCreateConfirm"),
        }))
      )
        return;
      await api.postgresCreateExtension(
        conn.id,
        database,
        name,
        values.schema || null,
      );
      host.notify(t("pgroles.extCreated", { name }));
      await reload();
    } catch (e) {
      fail(t("pgroles.extCreateFailed"), e);
    }
  };

  const drop = async (name: string) => {
    const ok = await confirmAction(host, conn, {
      title: t("pgroles.extDropTitle"),
      message: t("pgroles.extDropText", { name }),
      confirmLabel: t("pgroles.extDropTitle"),
      typed: name,
    });
    if (!ok) return;
    try {
      await api.postgresDropExtension(conn.id, database, name);
      host.notify(t("pgroles.extDropped", { name }));
      await reload();
    } catch (e) {
      fail(t("pgroles.extDropFailed"), e);
    }
  };

  const installed = data?.installed.filter((e) => matches(e.name)) ?? [];
  const available =
    data?.available.filter((e) => matches(e.name, e.comment)) ?? [];

  return (
    <div className="my-panel" style={panelStyle(font)}>
      <div className="my-bar">
        <span className="my-title">{t("pgroles.extTitle")}</span>
        <span className="my-badge">{database}</span>
        <span className="spacer" />
        <SearchBox
          value={filter}
          onChange={setFilter}
          label={t("pgroles.extSearch")}
        />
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
          <section className="my-section">
            <h3>{t("pgroles.extInstalled")}</h3>
            {installed.length === 0 ? (
              <p className="my-note">
                {t(needle ? "pgroles.extNoMatch" : "pgroles.extNone")}
              </p>
            ) : (
              <table className="my-table">
                <thead>
                  <tr>
                    <th>{t("pgroles.colName")}</th>
                    <th>{t("pgroles.extVersion")}</th>
                    <th>{t("pgroles.extSchema")}</th>
                    <th />
                  </tr>
                </thead>
                <tbody>
                  {installed.map((e) => (
                    <tr key={e.name}>
                      <td>{e.name}</td>
                      <td>{e.version}</td>
                      <td>{e.schema}</td>
                      <td className="actions">
                        <button
                          type="button"
                          className="btn compact ghost"
                          disabled={conn.readOnly}
                          title={
                            conn.readOnly ? t("conn.badge.roTitle") : undefined
                          }
                          onClick={() => void drop(e.name)}
                        >
                          {t("pgroles.extDrop")}
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>
          <section className="my-section">
            <h3>{t("pgroles.extAvailable")}</h3>
            {available.length === 0 ? (
              <p className="my-note">
                {t(needle ? "pgroles.extNoMatch" : "pgroles.extNoneAvailable")}
              </p>
            ) : (
              <table className="my-table">
                <thead>
                  <tr>
                    <th>{t("pgroles.colName")}</th>
                    <th>{t("pgroles.extVersion")}</th>
                    <th>{t("pgroles.extDescription")}</th>
                    <th />
                  </tr>
                </thead>
                <tbody>
                  {available.map((e) => (
                    <tr key={e.name}>
                      <td>{e.name}</td>
                      <td>{e.defaultVersion}</td>
                      <td>{e.comment}</td>
                      <td className="actions">
                        <button
                          type="button"
                          className="btn compact ghost"
                          disabled={conn.readOnly}
                          title={
                            conn.readOnly ? t("conn.badge.roTitle") : undefined
                          }
                          onClick={() => void create(e.name)}
                        >
                          {t("pgroles.extCreate")}
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
            {data.truncated && (
              <p className="my-note warn">
                {t("pgroles.listCut", { n: 1000 })}
              </p>
            )}
          </section>
        </div>
      )}
    </div>
  );
}
