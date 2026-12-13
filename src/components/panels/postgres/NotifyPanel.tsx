import { useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { locale, useT } from "../../../lib/i18n";
import { confirmProduction } from "../../../lib/protect";
import type { PgNotification } from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { clock, PanelRoot, useFollow } from "../redis/common";
import { type StreamIo, useStreamOf } from "../redis/useStream";

/** Notifications kept; older ones are dropped. */
const KEEP = 1000;

const LISTEN_IO: StreamIo<PgNotification> = {
  poll: api.postgresListenPoll,
  stop: api.postgresListenStop,
};

/** LISTEN on a connection of its own, and NOTIFY, for the database the tab was opened on. */
export function NotifyPanel({ conn, db, active, host, font }: PanelProps) {
  const t = useT();
  const stream = useStreamOf(active, KEEP, t("pgserver.hidden"), LISTEN_IO);
  const [target, setTarget] = useState("");
  const [channel, setChannel] = useState("");
  const [payload, setPayload] = useState("");
  const [sending, setSending] = useState(false);
  const { ref, onScroll } = useFollow<HTMLDivElement>(stream.total);

  // shortcut: a comma always separates channels, so a name holding one cannot be listened to.
  const names = target
    .split(",")
    .map((n) => n.trim())
    .filter(Boolean);
  const listen = () => {
    if (!channel && names.length === 1) setChannel(names[0]);
    return stream.start(() =>
      api.postgresListenStart(conn.id, db ?? null, names),
    );
  };
  const send = async () => {
    const what = t("pgserver.notifyWhat", { channel });
    if (!(await confirmProduction(host, conn, what, t("pgserver.notify"))))
      return;
    setSending(true);
    try {
      await api.postgresNotify(conn.id, db ?? null, channel, payload);
      host.notify(t("pgserver.sent", { channel }));
    } catch (e) {
      host.notify(toAppError(e).message, "error");
    }
    setSending(false);
  };
  const dropped = stream.total - stream.lines.length;

  return (
    <PanelRoot font={font}>
      <div className="rp-bar">
        <input
          type="text"
          className="grow"
          aria-label={t("pgserver.channels")}
          placeholder={t("pgserver.channelsPlaceholder")}
          spellCheck={false}
          disabled={stream.running}
          value={target}
          onChange={(e) => setTarget(e.target.value)}
          onKeyDown={(e) =>
            e.key === "Enter" && !stream.running && names.length > 0 && listen()
          }
        />
        {stream.running ? (
          <button type="button" className="btn danger" onClick={stream.stop}>
            {t("pgserver.stopListening")}
          </button>
        ) : (
          <button
            type="button"
            className="btn primary"
            disabled={names.length === 0}
            onClick={listen}
          >
            {t("pgserver.listen")}
          </button>
        )}
        <button
          type="button"
          className="btn ghost"
          disabled={stream.lines.length === 0}
          onClick={() =>
            host.copy(
              stream.lines
                .map(
                  (l) =>
                    `${clock(l.atMs)} ${l.channel} pid ${l.pid} ${l.payload}`,
                )
                .join("\n"),
              t("panels.pubsub.copyWhat", { n: stream.lines.length }),
            )
          }
        >
          {t("common.copy")}
        </button>
      </div>
      <div className="rp-note">
        {stream.running
          ? t("pgserver.running", {
              db: db ?? "",
              total: stream.total.toLocaleString(locale()),
              keep: KEEP.toLocaleString(locale()),
              minutes: Math.round((stream.limits?.maxSeconds ?? 600) / 60),
            })
          : stream.stopped
            ? t("pgserver.stoppedStatus", {
                reason: stream.stopped,
                n: stream.total.toLocaleString(locale()),
              })
            : t("pgserver.notListening")}
        {dropped > 0 &&
          ` ${t("panels.pubsub.dropped", { n: dropped.toLocaleString(locale()) })}`}
      </div>
      {stream.error && <ErrorBox error={stream.error} />}
      <div className="rp-log" ref={ref} onScroll={onScroll}>
        {stream.lines.length === 0 && (
          <p className="rp-empty">
            {stream.running ? t("pgserver.waiting") : t("pgserver.listenToSee")}
          </p>
        )}
        {stream.lines.map((l) => (
          <div key={l.seq}>
            <span className="rp-time">{clock(l.atMs)}</span>
            <span className="rp-chan">{l.channel}</span>
            <span className="rp-time">pid {l.pid}</span>
            {l.payload}
          </div>
        ))}
      </div>

      <div className="rp-bar">
        <input
          type="text"
          aria-label={t("pgserver.notifyTo")}
          placeholder={t("pgserver.channel")}
          spellCheck={false}
          value={channel}
          onChange={(e) => setChannel(e.target.value)}
        />
        <input
          type="text"
          className="grow"
          aria-label={t("pgserver.payload")}
          placeholder={t("pgserver.payload")}
          spellCheck={false}
          value={payload}
          onChange={(e) => setPayload(e.target.value)}
          onKeyDown={(e) =>
            e.key === "Enter" && channel && !sending && !conn.readOnly && send()
          }
        />
        <button
          type="button"
          className="btn"
          disabled={!channel || sending || conn.readOnly}
          title={conn.readOnly ? t("conn.badge.roTitle") : undefined}
          onClick={send}
        >
          {t("pgserver.notify")}
        </button>
      </div>
    </PanelRoot>
  );
}
