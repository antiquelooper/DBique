import { useEffect, useRef, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { locale, useT } from "../../../lib/i18n";
import type {
  AppError,
  Connection,
  RedisMemGroup,
  RedisMemPoll,
  RedisMemReport,
} from "../../../lib/types";
import { formatBytes, toAppError } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { formatDuration, PanelRoot } from "./common";

/** Sample sizes offered; the backend allows up to the last one. */
const SAMPLES = [1000, 10_000, 50_000, 100_000];
const DEFAULT_SAMPLE = 10_000;
const POLL_MS = 400;
const DEPTHS = [1, 2, 3];

// `Connection.production` comes with the production-connection setting; tolerate its absence.
const isProduction = (conn: Connection) =>
  "production" in conn && conn.production === true;

/** One CSV field: quoted when it holds a comma, quote or line break. */
const cell = (v: string | number | null) => {
  const s = v === null ? "" : String(v);
  return /[",\r\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
};

/** CSV text with a header line; the header names are fixed so the file reads the same in any language. */
const toCsv = (header: string[], rows: (string | number | null)[][]) =>
  [header, ...rows].map((r) => r.map(cell).join(",")).join("\r\n");

const percent = (part: number, whole: number) =>
  whole > 0 ? (part / whole) * 100 : 0;

function Share({ bytes, whole }: { bytes: number; whole: number }) {
  const pct = percent(bytes, whole);
  return (
    <div className="mem-share">
      <div className="mem-bar">
        <span style={{ width: `${Math.min(100, pct)}%` }} />
      </div>
      <span className="mem-pct">{pct.toFixed(1)}%</span>
    </div>
  );
}

/** Sampled memory analysis of one Redis database. */
export function MemoryPanel({ conn, db, host, font }: PanelProps) {
  const t = useT();
  const dbName = db ?? "0";
  const [sample, setSample] = useState(DEFAULT_SAMPLE);
  const [dbSize, setDbSize] = useState<number | null>(null);
  const [running, setRunning] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [progress, setProgress] = useState<RedisMemPoll | null>(null);
  const [report, setReport] = useState<RedisMemReport | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [depth, setDepth] = useState(1);
  const job = useRef<string | null>(null);
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    api
      .redisDbSize(conn.id, dbName)
      .then((n) => alive.current && setDbSize(n))
      .catch(() => {});
    return () => {
      // Closing the tab ends the scan; the server is not left working for nobody.
      alive.current = false;
      if (job.current) api.redisMemStop(job.current).catch(() => {});
    };
  }, [conn.id, dbName]);

  const start = async () => {
    if (
      isProduction(conn) &&
      !(await host.confirm({
        title: t("redismem.prodTitle"),
        message: t("redismem.prodMessage", {
          name: conn.name,
          count: sample.toLocaleString(locale()),
        }),
        confirmLabel: t("redismem.prodConfirm"),
        danger: false,
      }))
    ) {
      return;
    }
    setError(null);
    setReport(null);
    setProgress(null);
    setStopping(false);
    setRunning(true);
    try {
      const started = await api.redisMemStart(conn.id, dbName, sample);
      job.current = started.job;
      for (;;) {
        const p = await api.redisMemPoll(started.job);
        if (!alive.current) return;
        setProgress(p);
        if (!p.running) {
          if (p.error) setError({ kind: "query", message: p.error });
          setReport(p.report);
          setDbSize(p.report?.dbSize ?? dbSize);
          break;
        }
        await new Promise((resolve) => setTimeout(resolve, POLL_MS));
        if (!alive.current) return;
      }
    } catch (e) {
      if (alive.current) setError(toAppError(e));
    } finally {
      job.current = null;
      if (alive.current) setRunning(false);
    }
  };

  const stop = () => {
    if (!job.current) return;
    setStopping(true);
    api.redisMemStop(job.current).catch(() => {});
  };

  const copyCsv = (header: string[], rows: (string | number | null)[][]) =>
    host.copy(
      toCsv(header, rows),
      t("redismem.copiedCsv", { n: rows.length.toLocaleString(locale()) }),
    );

  const prefixRows: RedisMemGroup[] = report?.prefixes[depth - 1] ?? [];

  return (
    <PanelRoot font={font}>
      <p className="rp-note">{t("redismem.intro")}</p>
      <div className="rp-bar">
        <label>
          {t("redismem.sample")}
          <select
            value={sample}
            disabled={running}
            onChange={(e) => setSample(Number(e.target.value))}
          >
            {SAMPLES.map((n) => (
              <option key={n} value={n}>
                {n.toLocaleString(locale())}
              </option>
            ))}
          </select>
        </label>
        {running ? (
          <button
            type="button"
            className="btn danger"
            disabled={stopping}
            onClick={stop}
          >
            {stopping ? t("redismem.stopping") : t("redismem.stop")}
          </button>
        ) : (
          <button type="button" className="btn primary" onClick={start}>
            {report ? t("redismem.restart") : t("redismem.start")}
          </button>
        )}
        {running && progress && (
          <span className="rp-note">
            {t("redismem.progress", {
              scanned: progress.scanned.toLocaleString(locale()),
              total: progress.total.toLocaleString(locale()),
              bytes: formatBytes(progress.bytes),
            })}
          </span>
        )}
        {!running && dbSize !== null && (
          <span className="rp-note">
            {t(
              dbSize <= sample ? "redismem.sampleAll" : "redismem.sampleHint",
              {
                db: dbName,
                total: dbSize.toLocaleString(locale()),
                count: sample.toLocaleString(locale()),
              },
            )}
          </span>
        )}
      </div>
      {error && <ErrorBox error={error} />}
      {report && (
        <>
          <section className="rp-card">
            <h3>{t("redismem.summary")}</h3>
            <dl>
              <dt>{t("redismem.keys")}</dt>
              <dd>
                {t("redismem.keysOf", {
                  sampled: report.sampled.toLocaleString(locale()),
                  total: report.dbSize.toLocaleString(locale()),
                })}
              </dd>
              <dt>{t("redismem.sampledBytes")}</dt>
              <dd>{formatBytes(report.bytes)}</dd>
              <dt>{t("redismem.estimated")}</dt>
              <dd>{formatBytes(report.estimatedBytes)}</dd>
              {report.usedMemory !== null && (
                <>
                  <dt>{t("redismem.usedMemory")}</dt>
                  <dd>{formatBytes(report.usedMemory)}</dd>
                </>
              )}
            </dl>
            <p className="rp-note">
              {report.cancelled
                ? t("redismem.noteCancelled")
                : report.complete
                  ? t("redismem.noteComplete")
                  : t("redismem.noteSample", {
                      total: report.dbSize.toLocaleString(locale()),
                    })}
            </p>
          </section>

          <section>
            <div className="rp-bar">
              <h3 className="mem-h">{t("redismem.top")}</h3>
              <span className="rp-note">{t("redismem.topHint")}</span>
              <button
                type="button"
                className="btn"
                disabled={report.top.length === 0}
                onClick={() =>
                  copyCsv(
                    ["key", "type", "bytes", "elements", "ttl_ms"],
                    report.top.map((k) => [
                      k.key,
                      k.type,
                      k.bytes,
                      k.elements,
                      k.ttlMs,
                    ]),
                  )
                }
              >
                {t("redismem.copyCsv")}
              </button>
            </div>
            {report.top.length === 0 ? (
              <p className="rp-empty">{t("redismem.empty")}</p>
            ) : (
              <table className="rp-table">
                <thead>
                  <tr>
                    <th>{t("redismem.colKey")}</th>
                    <th>{t("redismem.colType")}</th>
                    <th className="num">{t("redismem.colSize")}</th>
                    <th className="num">{t("redismem.colElements")}</th>
                    <th className="num">{t("redismem.colTtl")}</th>
                  </tr>
                </thead>
                <tbody>
                  {report.top.map((k) => (
                    <tr
                      key={k.key}
                      className="mem-key"
                      onDoubleClick={() =>
                        host.openKey(conn.id, dbName, k.key, k.type, {
                          preview: true,
                        })
                      }
                    >
                      <td className="mono">{k.key}</td>
                      <td>{k.type}</td>
                      <td className="num" title={`${k.bytes} B`}>
                        {formatBytes(k.bytes)}
                      </td>
                      <td className="num">
                        {k.elements === null
                          ? ""
                          : k.elements.toLocaleString(locale())}
                      </td>
                      <td className="num">
                        {k.ttlMs === null
                          ? t("redismem.noTtl")
                          : formatDuration(Math.ceil(k.ttlMs / 1000))}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>

          <section>
            <div className="rp-bar">
              <h3 className="mem-h">{t("redismem.prefixes")}</h3>
              {DEPTHS.map((n) => (
                <button
                  key={n}
                  type="button"
                  className="btn toggle"
                  aria-pressed={depth === n}
                  onClick={() => setDepth(n)}
                >
                  {t("redismem.depth", { n })}
                </button>
              ))}
              <button
                type="button"
                className="btn"
                disabled={prefixRows.length === 0}
                onClick={() =>
                  copyCsv(
                    ["prefix", "keys", "bytes"],
                    prefixRows.map((g) => [g.name, g.keys, g.bytes]),
                  )
                }
              >
                {t("redismem.copyCsv")}
              </button>
            </div>
            {prefixRows.length === 0 ? (
              <p className="rp-empty">{t("redismem.empty")}</p>
            ) : (
              <table className="rp-table">
                <thead>
                  <tr>
                    <th>{t("redismem.colPrefix")}</th>
                    <th className="num">{t("redismem.colKeys")}</th>
                    <th className="num">{t("redismem.colSize")}</th>
                    <th>{t("redismem.colShare")}</th>
                  </tr>
                </thead>
                <tbody>
                  {prefixRows.map((g) => (
                    <tr key={g.name}>
                      <td className="mono">
                        {g.name === "" ? t("redismem.noPrefix") : g.name}
                      </td>
                      <td className="num">{g.keys.toLocaleString(locale())}</td>
                      <td className="num" title={`${g.bytes} B`}>
                        {formatBytes(g.bytes)}
                      </td>
                      <td>
                        <Share bytes={g.bytes} whole={report.bytes} />
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
            {report.prefixesTruncated && (
              <p className="rp-note">{t("redismem.prefixesCut")}</p>
            )}
          </section>

          <section>
            <div className="rp-bar">
              <h3 className="mem-h">{t("redismem.types")}</h3>
              <button
                type="button"
                className="btn"
                disabled={report.types.length === 0}
                onClick={() =>
                  copyCsv(
                    ["type", "keys", "bytes"],
                    report.types.map((g) => [g.name, g.keys, g.bytes]),
                  )
                }
              >
                {t("redismem.copyCsv")}
              </button>
            </div>
            <table className="rp-table">
              <thead>
                <tr>
                  <th>{t("redismem.colType")}</th>
                  <th className="num">{t("redismem.colKeys")}</th>
                  <th className="num">{t("redismem.colSize")}</th>
                  <th>{t("redismem.colShare")}</th>
                </tr>
              </thead>
              <tbody>
                {report.types.map((g) => (
                  <tr key={g.name}>
                    <td>{g.name}</td>
                    <td className="num">{g.keys.toLocaleString(locale())}</td>
                    <td className="num" title={`${g.bytes} B`}>
                      {formatBytes(g.bytes)}
                    </td>
                    <td>
                      <Share bytes={g.bytes} whole={report.bytes} />
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </section>
        </>
      )}
    </PanelRoot>
  );
}
