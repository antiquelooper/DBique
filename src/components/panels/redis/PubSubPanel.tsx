import { useCallback, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { locale, useT } from "../../../lib/i18n";
import { confirmProduction } from "../../../lib/protect";
import type { AppError, PubsubChannels } from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { clock, PanelRoot, useFollow, usePoll } from "./common";
import { useStream } from "./useStream";

/** Messages kept; older ones are dropped. */
const KEEP = 1000;

/** PUBSUB channels, a live subscription on a dedicated connection, and PUBLISH. */
export function PubSubPanel({ conn, active, host, font }: PanelProps) {
  const t = useT();
  const stream = useStream(active, KEEP, t("panels.pubsub.hidden"));
  const [channels, setChannels] = useState<PubsubChannels | null>(null);
  const [listError, setListError] = useState<AppError | null>(null);
  const [match, setMatch] = useState("");
  const [target, setTarget] = useState("");
  const [asPattern, setAsPattern] = useState(false);
  const [pubChannel, setPubChannel] = useState("");
  const [pubMessage, setPubMessage] = useState("");
  const [sending, setSending] = useState(false);
  const { ref, onScroll } = useFollow<HTMLDivElement>(stream.total);

  const loadChannels = useCallback(async () => {
    try {
      setChannels(await api.redisPubsubChannels(conn.id, match.trim() || null));
      setListError(null);
    } catch (e) {
      setListError(toAppError(e));
    }
  }, [conn.id, match]);
  usePoll(active, null, loadChannels);

  const names = target
    .split(",")
    .map((n) => n.trim())
    .filter(Boolean);
  const subscribe = () => {
    if (!pubChannel && !asPattern && names.length === 1)
      setPubChannel(names[0]);
    return stream.start(() =>
      api.redisSubscribeStart(
        conn.id,
        asPattern ? [] : names,
        asPattern ? names : [],
      ),
    );
  };
  const publish = async () => {
    const what = t("conn.write.publish", { channel: pubChannel });
    if (!(await confirmProduction(host, conn, what))) return;
    setSending(true);
    try {
      const n = await api.redisPublish(conn.id, pubChannel, pubMessage);
      host.notify(
        t(
          n === 1
            ? "panels.pubsub.deliveredOne"
            : "panels.pubsub.deliveredMany",
          {
            n,
          },
        ),
      );
    } catch (e) {
      host.notify(toAppError(e).message, "error");
    }
    setSending(false);
  };
  const dropped = stream.total - stream.lines.length;

  return (
    <PanelRoot font={font}>
      <details className="rp-raw">
        <summary>
          {channels
            ? t("panels.pubsub.activeChannelsCount", {
                total: channels.total.toLocaleString(locale()),
                patterns: channels.patterns.toLocaleString(locale()),
              })
            : t("panels.pubsub.activeChannels")}
        </summary>
        <div className="rp-bar" style={{ padding: 8 }}>
          <input
            type="text"
            className="grow"
            aria-label={t("panels.pubsub.channelPattern")}
            placeholder={t("panels.pubsub.globPlaceholder")}
            spellCheck={false}
            value={match}
            onChange={(e) => setMatch(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && loadChannels()}
          />
          <button type="button" className="btn ghost" onClick={loadChannels}>
            {t("common.refresh")}
          </button>
        </div>
        {listError && <ErrorBox error={listError} />}
        {channels && channels.channels.length > 0 && (
          <table className="rp-table">
            <thead>
              <tr>
                <th>{t("panels.pubsub.colChannel")}</th>
                <th className="num">{t("panels.pubsub.colSubscribers")}</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {channels.channels.map((c) => (
                <tr key={c.name}>
                  <td className="mono">{c.name}</td>
                  <td className="num">{c.subscribers}</td>
                  <td>
                    <button
                      type="button"
                      className="btn compact ghost"
                      onClick={() => {
                        setTarget(c.name);
                        setAsPattern(false);
                      }}
                    >
                      {t("panels.pubsub.use")}
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        {channels && channels.total > channels.channels.length && (
          <p className="rp-note" style={{ padding: "0 8px" }}>
            {t("panels.pubsub.showing", {
              shown: channels.channels.length,
              total: channels.total.toLocaleString(locale()),
            })}
          </p>
        )}
        {channels?.total === 0 && (
          <p className="rp-note" style={{ padding: "0 8px 8px" }}>
            {t("panels.pubsub.noChannels")}
          </p>
        )}
      </details>

      <div className="rp-bar">
        <input
          type="text"
          className="grow"
          aria-label={t(
            asPattern ? "panels.pubsub.patterns" : "panels.pubsub.channels",
          )}
          placeholder={t(
            asPattern
              ? "panels.pubsub.patternsPlaceholder"
              : "panels.pubsub.channelsPlaceholder",
          )}
          spellCheck={false}
          disabled={stream.running}
          value={target}
          onChange={(e) => setTarget(e.target.value)}
          onKeyDown={(e) =>
            e.key === "Enter" &&
            !stream.running &&
            names.length > 0 &&
            subscribe()
          }
        />
        <label>
          <input
            type="checkbox"
            checked={asPattern}
            disabled={stream.running}
            onChange={(e) => setAsPattern(e.target.checked)}
          />
          {t("panels.pubsub.pattern")}
        </label>
        {stream.running ? (
          <button type="button" className="btn danger" onClick={stream.stop}>
            {t("panels.pubsub.unsubscribe")}
          </button>
        ) : (
          <button
            type="button"
            className="btn primary"
            disabled={names.length === 0}
            onClick={subscribe}
          >
            {t("panels.pubsub.subscribe")}
          </button>
        )}
        <button
          type="button"
          className="btn ghost"
          disabled={stream.lines.length === 0}
          onClick={() =>
            host.copy(
              stream.lines
                .map((l) => `${clock(l.atMs)} ${l.channel ?? ""} ${l.text}`)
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
          ? t("panels.pubsub.running", {
              total: stream.total.toLocaleString(locale()),
              keep: KEEP.toLocaleString(locale()),
              minutes: Math.round((stream.limits?.maxSeconds ?? 600) / 60),
            })
          : stream.stopped
            ? t("panels.pubsub.stoppedStatus", {
                reason: stream.stopped,
                n: stream.total.toLocaleString(locale()),
              })
            : t("panels.pubsub.notSubscribed")}
        {dropped > 0 &&
          ` ${t("panels.pubsub.dropped", { n: dropped.toLocaleString(locale()) })}`}
      </div>
      {stream.error && <ErrorBox error={stream.error} />}
      <div className="rp-log" ref={ref} onScroll={onScroll}>
        {stream.lines.length === 0 && (
          <p className="rp-empty">
            {stream.running
              ? t("panels.pubsub.waiting")
              : t("panels.pubsub.subscribeToSee")}
          </p>
        )}
        {stream.lines.map((l) => (
          <div key={l.seq}>
            <span className="rp-time">{clock(l.atMs)}</span>
            <span className="rp-chan">
              {l.pattern ? `${l.pattern} → ` : ""}
              {l.channel}
            </span>
            {l.text}
          </div>
        ))}
      </div>

      <div className="rp-bar">
        <input
          type="text"
          aria-label={t("panels.pubsub.publishTo")}
          placeholder={t("panels.pubsub.channel")}
          spellCheck={false}
          value={pubChannel}
          onChange={(e) => setPubChannel(e.target.value)}
        />
        <input
          type="text"
          className="grow"
          aria-label={t("panels.pubsub.message")}
          placeholder={t("panels.pubsub.message")}
          spellCheck={false}
          value={pubMessage}
          onChange={(e) => setPubMessage(e.target.value)}
          onKeyDown={(e) =>
            e.key === "Enter" && pubChannel && !sending && publish()
          }
        />
        <button
          type="button"
          className="btn"
          disabled={!pubChannel || sending}
          onClick={publish}
        >
          {t("panels.pubsub.publish")}
        </button>
      </div>
    </PanelRoot>
  );
}
