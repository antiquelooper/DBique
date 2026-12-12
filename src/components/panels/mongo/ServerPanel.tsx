import { useCallback, useRef } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { locale, useT } from "../../../lib/i18n";
import type { MongoHostInfo, MongoServerStatus } from "../../../lib/types";
import { formatBytes, formatSeconds } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { AutoRefreshControl, useAutoRefresh } from "../autoRefresh";
import { Bar, Card, PanelBar, useLoad } from "./common";
import {
  activeTotal,
  cache,
  connections,
  interval,
  latencyMs,
  levels,
  pair,
  perSecond,
  pushHistory,
  type Sample,
  sparkPoints,
} from "./serverStats";

const MB = 1024 * 1024;
const MIN_WINDOW_MS = 1000;
/** Shown in this order; the server reports `getmore` in lower case. */
const OPERATIONS: [string, string][] = [
  ["insert", "insert"],
  ["query", "query"],
  ["update", "update"],
  ["delete", "delete"],
  ["command", "command"],
  ["getmore", "getMore"],
];
const LATENCIES = ["reads", "writes", "commands"] as const;

/** 1234.5 -> "1,235", 3.14 -> "3.1": one decimal below 10. */
const number = (n: number) =>
  n.toLocaleString(locale(), { maximumFractionDigits: n < 10 ? 1 : 0 });

const percent = (n: number) =>
  `${n.toLocaleString(locale(), { maximumFractionDigits: 1 })}%`;

/** The last few total rates as a line; nothing to draw before there are two. */
function Sparkline({ values, label }: { values: number[]; label: string }) {
  if (values.length < 2) return null;
  return (
    <svg
      className="mp-spark"
      viewBox="0 0 120 28"
      preserveAspectRatio="none"
      role="img"
      aria-label={label}
    >
      <polyline points={sparkPoints(values, 120, 28)} />
    </svg>
  );
}

/** serverStatus as cards, with rates from consecutive samples. */
export function ServerPanel({ conn, active }: PanelProps) {
  const t = useT();
  const auto = useAutoRefresh(true);
  // The latest result keeps the sample the next rates are measured from, and the recent total
  // rates for the sparkline.
  const latest = useRef<{
    now: Sample;
    prev: Sample | null;
    history: number[];
  } | null>(null);
  const load = useCallback(async () => {
    const before = latest.current;
    // Rates over less than a second are noise: a refresh that soon after the last one shows it again.
    if (before && Date.now() - before.now.at < MIN_WINDOW_MS) return before;
    const status = await api.mongoServerStatus(conn.id);
    const now: Sample = { status, at: Date.now() };
    const prev = before?.now ?? null;
    const next = {
      now,
      prev,
      history: pushHistory(before?.history ?? [], prev, now),
    };
    latest.current = next;
    return next;
  }, [conn.id]);
  const { data, error, loading, reload } = useLoad(load, active, auto.ms);
  const loadHost = useCallback(() => api.mongoHostInfo(conn.id), [conn.id]);
  const host = useLoad(loadHost, active, null);

  const status = data?.now.status;
  const prev = data?.prev ?? null;
  const now = data?.now;
  const secs = now ? interval(prev, now) : null;
  const note =
    secs === null
      ? t("mongo.server.sinceStart")
      : t("mongo.server.avg", { n: Math.round(secs) });

  return (
    <div className="mp">
      <PanelBar
        title={t("mongo.server.title")}
        loading={loading}
        onRefresh={reload}
      >
        <AutoRefreshControl auto={auto} />
      </PanelBar>
      <div className="mp-body">
        {error && <ErrorBox error={error} />}
        {data && status && now && (
          <>
            <Headline status={status} info={host.data} />
            <div className="mp-cards">
              <OperationsCard
                status={status}
                now={now}
                prev={prev}
                note={note}
                history={data.history}
              />
              <LatencyCard now={now} prev={prev} note={note} />
              <ConnectionsCard status={status} />
              <CacheCard status={status} />
              <QueuesCard status={status} />
              <NetworkCard now={now} prev={prev} note={note} />
              <Card
                title={t("mongo.server.memory")}
                rows={[
                  [
                    t("mongo.server.resident"),
                    pair(status.memory, "resident") === undefined
                      ? "–"
                      : formatBytes(
                          (pair(status.memory, "resident") ?? 0) * MB,
                        ),
                  ],
                ]}
              />
              {status.repl && (
                <Card
                  title={t("mongo.server.repl")}
                  rows={[
                    [t("mongo.server.replState"), status.repl.state],
                    [t("mongo.server.replSet"), status.repl.set],
                    [t("mongo.server.replMembers"), status.repl.members],
                    [
                      t("mongo.server.replLag"),
                      status.repl.maxLagSecs === null
                        ? "–"
                        : t("mongo.server.seconds", {
                            n: status.repl.maxLagSecs,
                          }),
                    ],
                  ]}
                />
              )}
            </div>
          </>
        )}
      </div>
    </div>
  );
}

/** version · process · storage engine · uptime · host (OS · cores · memory) */
function Headline({
  status,
  info,
}: {
  status: MongoServerStatus;
  info: MongoHostInfo | null;
}) {
  const t = useT();
  const machine = info
    ? [
        info.os,
        info.cores === null ? null : t("mongo.server.cores", { n: info.cores }),
        info.memoryMb === null ? null : formatBytes(info.memoryMb * MB),
      ]
        .filter(Boolean)
        .join(" · ")
    : "";
  const text = [
    status.version,
    status.process,
    status.storageEngine,
    t("mongo.server.up", { time: formatSeconds(status.uptimeSecs) }),
    machine ? `${status.host} (${machine})` : status.host,
  ]
    .filter(Boolean)
    .join(" · ");
  return <p className="mp-head">{text}</p>;
}

function OperationsCard({
  status,
  now,
  prev,
  note,
  history,
}: {
  status: MongoServerStatus;
  now: Sample;
  prev: Sample | null;
  note: string;
  history: number[];
}) {
  const t = useT();
  return (
    <Card
      title={t("mongo.server.ops")}
      note={note}
      rows={OPERATIONS.filter(
        ([key]) => pair(status.opcounters, key) !== undefined,
      ).map(([key, label]) => {
        const rate = perSecond((s) => pair(s.opcounters, key), prev, now);
        return [label, rate === null ? "–" : number(rate)];
      })}
    >
      <Sparkline values={history} label={t("mongo.server.opsSpark")} />
    </Card>
  );
}

function LatencyCard({
  now,
  prev,
  note,
}: {
  now: Sample;
  prev: Sample | null;
  note: string;
}) {
  const t = useT();
  const kinds = LATENCIES.filter((name) =>
    now.status.opLatencies.some((l) => l.name === name),
  );
  if (kinds.length === 0) return null;
  return (
    <Card
      title={t("mongo.server.latency")}
      note={note}
      rows={kinds.map((name) => {
        const ms = latencyMs(name, prev, now);
        return [
          t(`mongo.server.latency.${name}`),
          ms === null
            ? "–"
            : `${ms.toLocaleString(locale(), { maximumFractionDigits: 2 })} ms`,
        ];
      })}
    />
  );
}

function ConnectionsCard({ status }: { status: MongoServerStatus }) {
  const t = useT();
  const c = connections(status);
  if (!c) return null;
  return (
    <Card
      title={t("mongo.server.connections")}
      level={levels(status).connections}
      hint={t("mongo.server.warnConnections")}
      rows={[
        [
          t("mongo.server.connCurrent"),
          `${c.current.toLocaleString(locale())} / ${c.max.toLocaleString(locale())} (${percent(c.percent)})`,
        ],
        ...(c.active === null
          ? []
          : ([
              [t("mongo.server.connActive"), c.active.toLocaleString(locale())],
            ] as [string, string][])),
      ]}
    >
      <Bar percent={c.percent} />
    </Card>
  );
}

function CacheCard({ status }: { status: MongoServerStatus }) {
  const t = useT();
  const c = cache(status);
  if (!c) return null;
  return (
    <Card
      title={t("mongo.server.cache")}
      level={levels(status).cache}
      hint={t("mongo.server.warnCache")}
      rows={[
        [
          t("mongo.server.cacheUsed"),
          `${formatBytes(c.used)} / ${formatBytes(c.max)} (${percent(c.usedPercent)})`,
        ],
        [
          t("mongo.server.cacheDirty"),
          `${formatBytes(c.dirty)} (${percent(c.dirtyPercent)})`,
        ],
      ]}
    >
      <Bar percent={c.usedPercent} />
    </Card>
  );
}

function QueuesCard({ status }: { status: MongoServerStatus }) {
  const t = useT();
  if (status.queued.length === 0 && status.activeClients.length === 0) {
    return null;
  }
  return (
    <Card
      title={t("mongo.server.queues")}
      level={levels(status).queues}
      hint={t("mongo.server.warnQueues")}
      rows={[
        [
          t("mongo.server.queuedReaders"),
          (pair(status.queued, "readers") ?? 0).toLocaleString(locale()),
        ],
        [
          t("mongo.server.queuedWriters"),
          (pair(status.queued, "writers") ?? 0).toLocaleString(locale()),
        ],
        [
          t("mongo.server.activeClients"),
          activeTotal(status).toLocaleString(locale()),
        ],
      ]}
    />
  );
}

function NetworkCard({
  now,
  prev,
  note,
}: {
  now: Sample;
  prev: Sample | null;
  note: string;
}) {
  const t = useT();
  if (now.status.network.length === 0) return null;
  const rate = (name: string) => {
    const n = perSecond((s) => pair(s.network, name), prev, now);
    return n === null ? "–" : `${formatBytes(Math.round(n))}/s`;
  };
  return (
    <Card
      title={t("mongo.server.network")}
      note={note}
      rows={[
        [t("mongo.server.netIn"), rate("bytesIn")],
        [t("mongo.server.netOut"), rate("bytesOut")],
      ]}
    />
  );
}
