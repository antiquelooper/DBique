import { useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { locale, useT } from "../../../lib/i18n";
import { ErrorBox } from "../../Modal";
import { clock, PanelRoot, useFollow } from "./common";
import { useStream } from "./useStream";

/** Lines the panel keeps: the backend stops MONITOR at this many. */
const KEEP = 5000;

/** MONITOR on a dedicated connection with hard caps. */
export function MonitorPanel({ conn, active, host, font }: PanelProps) {
  const t = useT();
  const stream = useStream(active, KEEP, t("panels.monitor.hidden"));
  const [filter, setFilter] = useState("");
  const needle = filter.trim().toLowerCase();
  const shown = needle
    ? stream.lines.filter((l) => l.text.toLowerCase().includes(needle))
    : stream.lines;
  const { ref, onScroll } = useFollow<HTMLDivElement>(shown.length);
  const { limits } = stream;

  return (
    <PanelRoot font={font}>
      <div className="rp-warn">
        {t("panels.monitor.warn", {
          seconds: limits?.maxSeconds ?? 30,
          lines: (limits?.maxLines ?? KEEP).toLocaleString(locale()),
        })}
      </div>
      <div className="rp-bar">
        {stream.running ? (
          <button type="button" className="btn danger" onClick={stream.stop}>
            {t("panels.monitor.stop")}
          </button>
        ) : (
          <button
            type="button"
            className="btn primary"
            onClick={() => stream.start(() => api.redisMonitorStart(conn.id))}
          >
            {t("panels.monitor.start")}
          </button>
        )}
        <input
          type="text"
          className="grow"
          aria-label={t("panels.monitor.filter")}
          placeholder={t("panels.monitor.filterPlaceholder")}
          spellCheck={false}
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
        />
        <button
          type="button"
          className="btn ghost"
          disabled={shown.length === 0}
          onClick={() =>
            host.copy(
              shown.map((l) => l.text).join("\n"),
              t("panels.monitor.copyWhat", { n: shown.length }),
            )
          }
        >
          {t("common.copy")}
        </button>
        <span className="rp-note">
          {stream.running
            ? t("panels.monitor.running", {
                n: stream.total.toLocaleString(locale()),
              })
            : stream.stopped
              ? t("panels.monitor.stoppedStatus", {
                  reason: stream.stopped,
                  n: stream.total.toLocaleString(locale()),
                })
              : t("panels.monitor.notRunning")}
          {needle &&
            t("panels.monitor.shown", {
              n: shown.length.toLocaleString(locale()),
            })}
        </span>
      </div>
      {stream.error && <ErrorBox error={stream.error} />}
      <div className="rp-log" ref={ref} onScroll={onScroll}>
        {shown.length === 0 && (
          <p className="rp-empty">
            {stream.running
              ? t("panels.monitor.waiting")
              : t("panels.monitor.pressStart")}
          </p>
        )}
        {shown.map((l) => (
          <div key={l.seq}>
            <span className="rp-time">{clock(l.atMs)}</span>
            {l.text}
          </div>
        ))}
      </div>
    </PanelRoot>
  );
}
