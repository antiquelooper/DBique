import { useEffect, useState } from "react";
import { locale, t, useT } from "../../lib/i18n";
import {
  LOG,
  type LogEntry,
  type ResultSet,
  type Run,
} from "../../lib/run/model";
import { Icon } from "../Icon";

/** Rows per page to choose from. The default, 100, is Workspace's. */
export const PAGE_SIZES = [50, 100, 200];

export const rowsText = (n: number) =>
  t(n === 1 ? "run.row1" : "run.rows", { n: n.toLocaleString(locale()) });

/** Tabs above the results of a script: one per result set, then the log. */
export function ResultTabs({
  run,
  onShow,
}: {
  run: Run;
  onShow: (index: number) => void;
}) {
  const t = useT();
  const failed = run.log.some((e) => e.status === "error");
  const tab = (index: number, label: string, title?: string) => (
    <button
      key={index}
      type="button"
      role="tab"
      aria-selected={run.shown === index}
      className={run.shown === index ? "result-tab selected" : "result-tab"}
      title={title}
      onClick={() => onShow(index)}
    >
      {label}
    </button>
  );
  return (
    <div className="result-tabs" role="tablist" aria-label={t("run.results")}>
      {run.sets.map((s, i) => tab(i, t("run.resultN", { n: i + 1 }), s.sql))}
      {tab(LOG, t("run.log"))}
      {failed && <span className="danger">●</span>}
    </div>
  );
}

/**
 * Page controls of a paged result: previous/next, jump, the page size and the
 * total (only on demand: counting can take long).
 */
export function Pager({
  set,
  busy,
  onPage,
  onSize,
  onCount,
}: {
  set: ResultSet;
  /** Something runs: the controls wait. */
  busy: boolean;
  onPage: (page: number) => void;
  onSize: (size: number) => void;
  /** Absent: the engine cannot count. */
  onCount?: () => Promise<void>;
}) {
  const t = useT();
  const paging = set.result.paging;
  const page = paging?.page ?? 0;
  const [draft, setDraft] = useState(String(page + 1));
  const [counting, setCounting] = useState(false);
  useEffect(() => setDraft(String(page + 1)), [page]);
  if (!paging) return null;

  const { pageSize, hasMore } = paging;
  const rows = set.result.rows.length;
  const first = page * pageSize + 1;
  const pages =
    set.total === undefined
      ? undefined
      : Math.max(1, Math.ceil(set.total / pageSize));
  const jump = () => {
    const n = Number.parseInt(draft, 10);
    const target = Number.isFinite(n)
      ? Math.max(1, Math.min(n, pages ?? n)) - 1
      : page;
    if (target === page) setDraft(String(page + 1));
    else onPage(target);
  };
  const count = async () => {
    setCounting(true);
    try {
      await onCount?.();
    } finally {
      setCounting(false);
    }
  };
  return (
    <div className="result-bar">
      <button
        type="button"
        className="btn compact"
        title={t("run.prevPage")}
        aria-label={t("run.prevPage")}
        disabled={busy || page === 0}
        onClick={() => onPage(page - 1)}
      >
        <Icon name="back" />
      </button>
      <label className="page-jump">
        {t("run.page")}
        <input
          className="page-input"
          type="number"
          min={1}
          max={pages}
          value={draft}
          disabled={busy}
          onChange={(e) => setDraft(e.target.value)}
          onBlur={jump}
          onKeyDown={(e) => e.key === "Enter" && jump()}
        />
        {pages !== undefined && <span className="muted">/ {pages}</span>}
      </label>
      <button
        type="button"
        className="btn compact"
        title={t("run.nextPage")}
        aria-label={t("run.nextPage")}
        disabled={busy || !hasMore}
        onClick={() => onPage(page + 1)}
      >
        <Icon name="chevron" />
      </button>
      <span className="muted">
        {rows > 0
          ? t("run.rowRange", {
              from: first.toLocaleString(locale()),
              to: (first + rows - 1).toLocaleString(locale()),
            })
          : t("run.noRowsHere")}
      </span>
      {set.total !== undefined ? (
        <span className="muted">
          {t("run.total", { n: set.total.toLocaleString(locale()) })}
        </span>
      ) : (
        onCount && (
          <button
            type="button"
            className="btn compact"
            title={t("run.countTip")}
            disabled={busy || counting}
            onClick={count}
          >
            {counting ? t("run.counting") : t("run.count")}
          </button>
        )
      )}
      <span className="spacer" />
      <label className="page-size">
        {t("run.pageSize")}
        <select
          className="page-select"
          value={pageSize}
          disabled={busy}
          onChange={(e) => onSize(Number(e.target.value))}
        >
          {[...new Set([...PAGE_SIZES, pageSize])]
            .sort((a, b) => a - b)
            .map((n) => (
              <option key={n} value={n}>
                {n}
              </option>
            ))}
        </select>
      </label>
    </div>
  );
}

/** Log rows drawn at first, and added by each "Show more": a script of tens of thousands of statements would freeze the tab. */
const LOG_ROWS = 500;

/** The Log tab: every statement of the run with what it did. */
export function RunLog({
  run,
  onShow,
}: {
  run: Run;
  onShow: (index: number) => void;
}) {
  const t = useT();
  const [rows, setRows] = useState(LOG_ROWS);
  const outcome = (e: LogEntry) => {
    if (e.status === "error")
      return <span className="danger">{t("run.failed")}</span>;
    if (e.status === "cancelled")
      return <span className="warn">{t("run.cancelled")}</span>;
    if (e.status === "skipped")
      return <span className="muted">{t("run.skipped")}</span>;
    const text =
      e.rows !== null
        ? rowsText(e.rows)
        : e.affected !== null
          ? t("run.affected", { n: e.affected.toLocaleString(locale()) })
          : t("run.ok");
    return e.set === undefined ? (
      text
    ) : (
      <button type="button" className="link" onClick={() => onShow(e.set ?? 0)}>
        {text}
      </button>
    );
  };
  return (
    <div className="run-log">
      <table>
        <thead>
          <tr>
            <th>#</th>
            <th>{t("run.logStatement")}</th>
            <th>{t("run.logResult")}</th>
            <th>{t("run.logTime")}</th>
          </tr>
        </thead>
        <tbody>
          {run.log.slice(0, rows).map((e, i) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: the log is fixed once a run ends.
            <tr key={i} className={e.status}>
              <td>{i + 1}</td>
              <td>
                <code className="run-log-sql" title={e.sql}>
                  {e.sql.replace(/\s+/g, " ").slice(0, 300)}
                </code>
                {e.error && (
                  <div className="run-log-error">{e.error.message}</div>
                )}
              </td>
              <td>{outcome(e)}</td>
              <td>
                {e.status === "skipped" ? "" : t("run.ms", { n: e.elapsedMs })}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {run.log.length > rows && (
        <button
          type="button"
          className="btn compact"
          onClick={() => setRows(rows + LOG_ROWS)}
        >
          {t("run.logMore", { n: run.log.length - rows })}
        </button>
      )}
      {run.rolledBack && (
        <p className="run-log-note warn">{t("run.rolledBackNote")}</p>
      )}
    </div>
  );
}
