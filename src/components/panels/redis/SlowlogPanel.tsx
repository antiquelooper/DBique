import { useCallback, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { locale, useT } from "../../../lib/i18n";
import { confirmAction } from "../../../lib/protect";
import type { AppError, SlowlogPage } from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { formatMicros, PanelRoot, usePoll } from "./common";

/** SLOWLOG GET 128. */
export function SlowlogPanel({ conn, active, host, font }: PanelProps) {
  const t = useT();
  const [page, setPage] = useState<SlowlogPage | null>(null);
  const [error, setError] = useState<AppError | null>(null);

  const load = useCallback(async () => {
    try {
      setPage(await api.redisSlowlog(conn.id));
      setError(null);
    } catch (e) {
      setError(toAppError(e));
    }
  }, [conn.id]);
  // Once when the tab is shown; refresh by hand after that.
  usePoll(active, null, load);

  const reset = async () => {
    const ok = await confirmAction(host, conn, {
      title: t("panels.slowlog.resetTitle"),
      message: t("panels.slowlog.resetText", {
        n: page?.total.toLocaleString(locale()) ?? "",
        name: conn.name,
      }),
      confirmLabel: t("panels.slowlog.reset"),
    });
    if (!ok) return;
    try {
      await api.redisSlowlogReset(conn.id);
      host.notify(t("panels.slowlog.resetDone"));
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
        <button
          type="button"
          className="btn danger"
          disabled={!page || page.total === 0}
          onClick={reset}
        >
          {t("panels.slowlog.resetButton")}
        </button>
        {page && (
          <span className="rp-note">
            {page.total > page.entries.length
              ? t("panels.slowlog.newest", {
                  shown: page.entries.length,
                  total: page.total.toLocaleString(locale()),
                })
              : t("panels.slowlog.entries", { n: page.entries.length })}
          </span>
        )}
      </div>
      {error && <ErrorBox error={error} />}
      {page &&
        (page.entries.length === 0 ? (
          <p className="rp-empty">{t("panels.slowlog.empty")}</p>
        ) : (
          <table className="rp-table">
            <thead>
              <tr>
                <th className="num">ID</th>
                <th>{t("panels.slowlog.colTime")}</th>
                <th className="num">{t("panels.slowlog.colDuration")}</th>
                <th>{t("panels.slowlog.colCommand")}</th>
                <th>{t("panels.slowlog.colClient")}</th>
              </tr>
            </thead>
            <tbody>
              {page.entries.map((e) => (
                <tr key={e.id}>
                  <td className="num">{e.id}</td>
                  <td>{new Date(e.atSecs * 1000).toLocaleString(locale())}</td>
                  <td className="num">{formatMicros(e.micros)}</td>
                  <td className="mono" title={e.command}>
                    {e.command}
                  </td>
                  <td className="mono">
                    {e.client}
                    {e.name && ` (${e.name})`}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        ))}
    </PanelRoot>
  );
}
