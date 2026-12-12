import { useCallback, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { locale, t, useT } from "../../../lib/i18n";
import type { AppError, InfoSection } from "../../../lib/types";
import { formatSeconds, toAppError } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { AutoRefreshControl, useAutoRefresh } from "../autoRefresh";
import { PanelRoot, usePoll } from "./common";

/** `keys=318,expires=2,avg_ttl=0` as "318 keys, 2 expiring". */
function keyspaceText(stats: string): string {
  const fields = new Map(
    stats.split(",").map((kv) => kv.split("=") as [string, string]),
  );
  const keys = Number(fields.get("keys") ?? 0).toLocaleString(locale());
  const expires = Number(fields.get("expires") ?? 0);
  return expires > 0
    ? t("panels.info.keyspaceExpiring", {
        keys,
        expires: expires.toLocaleString(locale()),
      })
    : t("panels.info.keyspaceKeys", { n: keys });
}

/** INFO as cards and, below them, every raw section. */
export function InfoPanel({ conn, active, font }: PanelProps) {
  const t = useT();
  const [sections, setSections] = useState<InfoSection[] | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const auto = useAutoRefresh(false);
  const [search, setSearch] = useState("");
  const [updated, setUpdated] = useState<Date | null>(null);

  const load = useCallback(async () => {
    try {
      setSections(await api.redisInfo(conn.id));
      setError(null);
      setUpdated(new Date());
    } catch (e) {
      setError(toAppError(e));
    }
  }, [conn.id]);
  usePoll(active, auto.ms, load);

  const get = (section: string, key: string) =>
    sections
      ?.find((s) => s.name === section)
      ?.entries.find(([k]) => k === key)?.[1];
  const hits = Number(get("Stats", "keyspace_hits") ?? 0);
  const misses = Number(get("Stats", "keyspace_misses") ?? 0);
  const maxmemory = get("Memory", "maxmemory");
  const uptime = get("Server", "uptime_in_seconds");
  const master = get("Replication", "master_host");

  const cards: { title: string; rows: [string, string | undefined][] }[] = [
    {
      title: t("panels.info.server"),
      rows: [
        [t("panels.info.version"), get("Server", "redis_version")],
        [t("panels.info.mode"), get("Server", "redis_mode")],
        [
          t("panels.info.uptime"),
          uptime === undefined ? undefined : formatSeconds(Number(uptime)),
        ],
        [t("panels.info.port"), get("Server", "tcp_port")],
        ["OS", get("Server", "os")],
      ],
    },
    {
      title: t("panels.info.clients"),
      rows: [
        [t("panels.info.connected"), get("Clients", "connected_clients")],
        [t("panels.info.blocked"), get("Clients", "blocked_clients")],
        [t("panels.info.maxClients"), get("Clients", "maxclients")],
      ],
    },
    {
      title: t("panels.info.memory"),
      rows: [
        [t("panels.info.used"), get("Memory", "used_memory_human")],
        [t("panels.info.peak"), get("Memory", "used_memory_peak_human")],
        [
          t("panels.info.fragmentation"),
          get("Memory", "mem_fragmentation_ratio"),
        ],
        [
          t("panels.info.limit"),
          maxmemory === undefined
            ? undefined
            : maxmemory === "0"
              ? t("panels.info.noLimit")
              : get("Memory", "maxmemory_human"),
        ],
      ],
    },
    {
      title: t("panels.info.stats"),
      rows: [
        [t("panels.info.opsPerSec"), get("Stats", "instantaneous_ops_per_sec")],
        [t("panels.info.commands"), get("Stats", "total_commands_processed")],
        [
          t("panels.info.hitRatio"),
          hits + misses > 0
            ? t("panels.info.hitRatioText", {
                pct: ((hits / (hits + misses)) * 100).toFixed(1),
                hits: hits.toLocaleString(locale()),
                misses: misses.toLocaleString(locale()),
              })
            : get("Stats", "keyspace_hits") === undefined
              ? undefined
              : t("panels.info.noLookups"),
        ],
        [t("panels.info.expiredKeys"), get("Stats", "expired_keys")],
        [t("panels.info.evictedKeys"), get("Stats", "evicted_keys")],
      ],
    },
    {
      title: t("panels.info.keyspace"),
      rows: (sections?.find((s) => s.name === "Keyspace")?.entries ?? []).map(
        ([db, stats]) => [db, keyspaceText(stats)],
      ),
    },
    {
      title: t("panels.info.replication"),
      rows: [
        [t("panels.info.role"), get("Replication", "role")],
        [t("panels.info.replicas"), get("Replication", "connected_slaves")],
        [
          t("panels.info.master"),
          master === undefined
            ? undefined
            : `${master}:${get("Replication", "master_port") ?? ""}`,
        ],
        [t("panels.info.link"), get("Replication", "master_link_status")],
      ],
    },
  ];

  const needle = search.trim().toLowerCase();
  const raw = (sections ?? [])
    .map((s) => ({
      ...s,
      entries: needle
        ? s.entries.filter(
            ([k, v]) =>
              k.toLowerCase().includes(needle) ||
              v.toLowerCase().includes(needle),
          )
        : s.entries,
    }))
    .filter((s) => s.entries.length > 0);

  return (
    <PanelRoot font={font}>
      <div className="rp-bar">
        <button type="button" className="btn ghost" onClick={load}>
          {t("common.refresh")}
        </button>
        <AutoRefreshControl auto={auto} />
        <span className="rp-note">
          {updated
            ? t("panels.info.updated", {
                time: updated.toLocaleTimeString(locale()),
              })
            : t("common.loading")}
        </span>
      </div>
      {error && <ErrorBox error={error} />}
      {sections && (
        <>
          <div className="rp-cards">
            {cards.map((card) => {
              const rows = card.rows.filter(
                (r): r is [string, string] => r[1] !== undefined,
              );
              return (
                rows.length > 0 && (
                  <section className="rp-card" key={card.title}>
                    <h3>{card.title}</h3>
                    <dl>
                      {rows.map(([label, value]) => (
                        <div key={label} style={{ display: "contents" }}>
                          <dt>{label}</dt>
                          <dd>{value}</dd>
                        </div>
                      ))}
                    </dl>
                  </section>
                )
              );
            })}
          </div>
          <div className="rp-bar">
            <input
              type="text"
              className="grow"
              aria-label={t("panels.info.searchRaw")}
              placeholder={t("panels.info.searchRawPlaceholder")}
              spellCheck={false}
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
          </div>
          {raw.length === 0 && (
            <p className="rp-empty">{t("panels.info.noMatch")}</p>
          )}
          {raw.map((s) => (
            <details
              className="rp-raw"
              key={s.name}
              open={needle ? true : undefined}
            >
              <summary>
                {s.name} ({s.entries.length})
              </summary>
              <table className="rp-table">
                <tbody>
                  {s.entries.map(([k, v]) => (
                    <tr key={k}>
                      <td className="mono">{k}</td>
                      <td className="mono">{v}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </details>
          ))}
        </>
      )}
    </PanelRoot>
  );
}
