import { useEffect, useMemo, useState } from "react";
import { api } from "../../../lib/api";
import type { Host } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { confirmProduction } from "../../../lib/protect";
import type {
  AppError,
  MysqlSchemaDefs,
  MysqlSyncItem,
  MysqlSyncOptions,
  MysqlSyncPlan,
  MysqlSyncReport,
} from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { CodePreview } from "../../CodePreview";
import { Icon } from "../../Icon";
import { ErrorBox, Modal } from "../../Modal";
import type { Side } from "./SchemaDiff";

/** Where a column pairing is kept: B's table and A's column. */
const pairKey = (table: string, column: string) => `${table}\0${column}`;

type Defs = { a: MysqlSchemaDefs; b: MysqlSchemaDefs };

/** The pairings whose B column `b` still has. */
function keptPairs(
  pairs: Record<string, string>,
  b: MysqlSchemaDefs,
): Record<string, string> {
  const kept = Object.entries(pairs).filter(([key, from]) => {
    const table = b.tables.find((t) => t.name === key.split("\0")[0]);
    return (
      !from ||
      table?.def.columns.some(
        (c) => c.name.toLowerCase() === from.toLowerCase(),
      )
    );
  });
  return kept.length === Object.keys(pairs).length
    ? pairs
    : Object.fromEntries(kept);
}

/**
 * what it takes to make B (right) like A (left), as items to tick. Review & apply
 * shows the exact script, then runs it on B statement by statement; Open in query tab and Copy SQL
 * only hand the script over.
 */
export function SchemaSyncDialog({
  left,
  right,
  leftLabel,
  rightLabel,
  host,
  onApplied,
  onClose,
}: {
  left: Side;
  right: Side;
  leftLabel: string;
  rightLabel: string;
  host: Host;
  /** An apply ran (or was refused because B changed): the comparison behind this dialog is out of date. */
  onApplied: () => void;
  onClose: () => void;
}) {
  const t = useT();
  const [defs, setDefs] = useState<Defs | null>(null);
  const [plan, setPlan] = useState<MysqlSyncPlan | null>(null);
  // B's column each of A's only-in-A columns is renamed from, by `pairKey`.
  const [pairs, setPairs] = useState<Record<string, string>>({});
  // What the user ticked or cleared; the rest follows the default: checked unless destructive.
  const [picked, setPicked] = useState<Record<string, boolean>>({});
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);
  // What the last apply did; kept apart from `error` so reading B again does not wipe it.
  const [result, setResult] = useState<MysqlSyncReport | null>(null);
  const [applyError, setApplyError] = useState<AppError | null>(null);
  // The request id of the apply running now: Cancel stops it instead of closing the dialog.
  const [applying, setApplying] = useState<string | null>(null);
  // Bumped after an apply: A and B are read again.
  const [reads, setReads] = useState(0);

  const options = useMemo<MysqlSyncOptions>(
    () => ({
      pair:
        left.table !== undefined && right.table !== undefined
          ? [left.table, right.table]
          : null,
      renames: Object.entries(pairs)
        .filter(([, from]) => from)
        .map(([key, from]) => {
          const [table, to] = key.split("\0");
          return { table, from, to };
        }),
    }),
    [pairs, left.table, right.table],
  );

  // biome-ignore lint/correctness/useExhaustiveDependencies: `reads` only re-triggers the fetch.
  useEffect(() => {
    let live = true;
    Promise.all([
      api.mysqlSchemaDefs(
        left.conn.id,
        left.db,
        left.table !== undefined ? [left.table] : null,
        true,
      ),
      api.mysqlSchemaDefs(
        right.conn.id,
        right.db,
        right.table !== undefined ? [right.table] : null,
        false,
      ),
    ]).then(
      ([a, b]) => {
        if (!live) return;
        setDefs({ a, b });
        // An apply may have renamed or dropped the column a pairing names: that pairing goes.
        setPairs((p) => keptPairs(p, b));
      },
      (e) => live && setError(toAppError(e)),
    );
    return () => {
      live = false;
    };
  }, [
    left.conn.id,
    left.db,
    left.table,
    right.conn.id,
    right.db,
    right.table,
    reads,
  ]);

  // The plan depends on the pairings, so it is asked for again when one changes.
  useEffect(() => {
    if (!defs) return;
    let live = true;
    api.mysqlSyncPlan(defs.a, defs.b, options).then(
      (p) => {
        if (!live) return;
        setPlan(p);
        setError(null);
      },
      (e) => live && setError(toAppError(e)),
    );
    return () => {
      live = false;
    };
  }, [defs, options]);

  const on = (i: MysqlSyncItem) =>
    picked[i.id] ?? !(i.destructive || i.blocked);
  const items = plan?.items ?? [];
  const chosen = items.filter(on).length;
  const groups = useMemo(() => {
    const map = new Map<string, MysqlSyncItem[]>();
    for (const i of plan?.items ?? []) {
      const key = `${i.view ? "view" : "table"}\0${i.table}`;
      const list = map.get(key);
      if (list) list.push(i);
      else map.set(key, [i]);
    }
    return [...map.values()];
  }, [plan]);

  /** What a group of items says about its table or view: it is new, or gone from A, or changed. */
  const badge = (list: MysqlSyncItem[]) =>
    list.some((i) => i.id.startsWith("create"))
      ? t("menus.syncOnlyA")
      : list.some((i) => i.id.startsWith("drop"))
        ? t("menus.syncOnlyB")
        : t("menus.syncDiffers");

  const tick = (list: MysqlSyncItem[], value: boolean) =>
    setPicked((p) => ({
      ...p,
      ...Object.fromEntries(list.map((i) => [i.id, value])),
    }));

  const ticked = () => items.filter(on);
  const script = (d: Defs, list: MysqlSyncItem[]) =>
    api.mysqlSyncSql(
      d.a,
      d.b,
      options,
      list.map((i) => i.id),
    );

  /** Hands the script of the ticked items to `use` (the clipboard, a query tab); nothing runs. */
  const take = (use: (sql: string) => void) => async () => {
    if (!defs || !plan || chosen === 0) return;
    setBusy(true);
    setError(null);
    try {
      use(await script(defs, ticked()));
    } catch (e) {
      setError(toAppError(e));
    } finally {
      setBusy(false);
    }
  };

  const review = async () => {
    if (!defs || !plan || chosen === 0 || busy) return;
    const list = ticked();
    const destructive = list.some((i) => i.destructive);
    let ran = false;
    setBusy(true);
    setError(null);
    setResult(null);
    setApplyError(null);
    try {
      const sql = await script(defs, list);
      const ok = await host.confirm({
        title: t("menus.syncConfirmTitle", { target: rightLabel }),
        message: (
          <>
            {t("menus.syncConfirmText", { target: rightLabel })}
            {destructive && (
              <strong> {t("menus.syncConfirmDestructive")}</strong>
            )}
            <CodePreview text={sql} language="mysql" />
          </>
        ),
        confirmLabel: t("menus.syncApply"),
        danger: destructive,
        // B's name: the table when one table is compared, else the database. Production B always asks.
        typed:
          destructive || right.conn.production
            ? (right.table ?? right.db)
            : undefined,
      });
      if (!ok) return;
      if (
        !(await confirmProduction(
          host,
          right.conn,
          t("menus.syncProdWhat", { target: rightLabel }),
        ))
      )
        return;
      ran = true;
      const requestId = crypto.randomUUID();
      setApplying(requestId);
      setResult(
        await api.mysqlSyncApply(
          right.conn.id,
          requestId,
          right.db,
          defs.a,
          defs.b,
          options,
          list.map((i) => i.id),
        ),
      );
    } catch (e) {
      // Also when B changed and nothing ran: the comparison is out of date either way.
      setApplyError(toAppError(e));
    } finally {
      setBusy(false);
      setApplying(null);
      if (ran) {
        setPlan(null);
        setReads((n) => n + 1);
        onApplied();
      }
    }
  };

  return (
    <Modal
      title={t("menus.syncTitle")}
      className="wide sync"
      onClose={onClose}
      onSubmit={review}
      actions={
        <>
          <button
            type="button"
            className="btn ghost"
            onClick={
              applying
                ? () =>
                    api
                      .cancelQuery(right.conn.id, applying)
                      .catch((e) => setApplyError(toAppError(e)))
                : onClose
            }
          >
            {t("common.cancel")}
          </button>
          <button
            type="button"
            className="btn"
            disabled={!plan || chosen === 0 || busy}
            onClick={take((sql) => host.copy(sql, t("menus.syncCopied")))}
          >
            {t("menus.syncCopy")}
          </button>
          <button
            type="button"
            className="btn"
            disabled={!plan || chosen === 0 || busy}
            onClick={take((sql) => {
              host.newQuery(right.conn.id, sql, right.db);
              onClose();
            })}
          >
            {t("menus.syncOpenQuery")}
          </button>
          <button
            type="submit"
            className="btn primary"
            disabled={!plan || chosen === 0 || busy}
          >
            {t("menus.syncReview")}
          </button>
        </>
      }
    >
      {/* A's structure goes to B: the same A/B marks as the comparison tab. */}
      <p className="sync-route">
        <b className="diff-mark">A</b>
        <span className="diff-name">{leftLabel}</span>
        <Icon name="arrowRight" />
        <b className="diff-mark">B</b>
        <span className="diff-name">{rightLabel}</span>
      </p>
      <p className="sync-lead">{t("menus.syncLead")}</p>
      {error && <ErrorBox error={error} />}
      {applyError && <ErrorBox error={applyError} />}
      {result &&
        (result.error === null ? (
          <p className="sync-ok">
            {t("menus.syncApplied", { n: result.done, target: rightLabel })}
          </p>
        ) : (
          <div className="error-box sync-result" role="alert">
            <strong>
              {t("menus.syncFailedAt", {
                n: result.done + 1,
                total: result.statements.length,
              })}
            </strong>
            <code>{result.statements[result.done]}</code>
            <span>{result.error}</span>
            <span>
              {result.done === 0
                ? t("menus.syncNoneRan")
                : t("menus.syncAlreadyRan", { n: result.done })}
            </span>
            {result.done > 0 && (
              <CodePreview
                text={result.statements.slice(0, result.done).join("\n\n")}
                language="mysql"
              />
            )}
          </div>
        ))}
      {!plan && !error && (
        <p className="placeholder sync-lead">{t("common.loading")}</p>
      )}
      {plan?.notes.map((note) => (
        <p key={note} className="sync-note">
          {note}
        </p>
      ))}
      {plan && items.length === 0 && (
        <p className="sync-lead">
          {t(
            plan.notes.length > 0
              ? "menus.syncNothingElse"
              : "menus.syncIdentical",
          )}
        </p>
      )}
      {plan && items.length > 0 && (
        <>
          <div className="sync-bar">
            <span className="muted">
              {t("menus.syncSelected", { n: chosen, total: items.length })}
            </span>
            <span className="spacer" />
            <button
              type="button"
              className="btn compact ghost"
              onClick={() => tick(items, true)}
            >
              {t("menus.syncSelectAll")}
            </button>
            <button
              type="button"
              className="btn compact ghost"
              onClick={() => tick(items, false)}
            >
              {t("menus.syncClear")}
            </button>
          </div>
          <div className="sync-list">
            {groups.map((list) => {
              const { table, view } = list[0];
              const count = list.filter(on).length;
              const choices = view
                ? undefined
                : plan.renames.find((r) => r.table === table);
              return (
                <section key={`${view}\0${table}`} className="sync-group">
                  <header className="sync-group-head">
                    <label className="sync-check">
                      <input
                        type="checkbox"
                        aria-label={t("menus.syncSelectGroup", { table })}
                        checked={count === list.length}
                        ref={(el) => {
                          if (el)
                            el.indeterminate = count > 0 && count < list.length;
                        }}
                        onChange={(e) => tick(list, e.target.checked)}
                      />
                      <strong>
                        {view ? t("menus.syncViewName", { table }) : table}
                      </strong>
                    </label>
                    <span className="chip">{badge(list)}</span>
                  </header>
                  <ul className="sync-items">
                    {list.map((i) => (
                      <li
                        key={i.id}
                        className={
                          i.destructive ? "sync-item danger" : "sync-item"
                        }
                      >
                        <label
                          className="sync-check"
                          title={i.warning ? `${i.warning}\n\n${i.sql}` : i.sql}
                        >
                          <input
                            type="checkbox"
                            checked={on(i)}
                            onChange={(e) => tick([i], e.target.checked)}
                          />
                          <code>{i.label}</code>
                        </label>
                        {i.blocked && (
                          <p className="sync-item-warn">{i.warning}</p>
                        )}
                      </li>
                    ))}
                  </ul>
                  {choices && (
                    <div className="sync-renames">
                      <span
                        className="sync-renames-title"
                        title={t("menus.syncRenamedHint")}
                      >
                        {t("menus.syncRenamed")}
                      </span>
                      {choices.onlyA.map((a) => {
                        const key = pairKey(table, a.name);
                        const used = new Set(
                          choices.onlyA
                            .filter((o) => o.name !== a.name)
                            .map((o) => pairs[pairKey(table, o.name)]),
                        );
                        return (
                          <label key={a.name} className="sync-rename">
                            <code>{a.name}</code>
                            <span className="muted">{a.columnType}</span>
                            <span>{t("menus.syncInAWas")}</span>
                            <select
                              value={pairs[key] ?? ""}
                              aria-label={t("menus.syncRenamedFrom", {
                                name: a.name,
                              })}
                              onChange={(e) =>
                                setPairs((p) => ({
                                  ...p,
                                  [key]: e.target.value,
                                }))
                              }
                            >
                              <option value="">
                                {t("menus.syncOtherColumn")}
                              </option>
                              {choices.onlyB
                                .filter((b) => !used.has(b.name))
                                .map((b) => (
                                  <option key={b.name} value={b.name}>
                                    {b.name} ({b.columnType})
                                    {a.typeKey === b.typeKey
                                      ? ` · ${t("menus.syncSameType")}`
                                      : ""}
                                  </option>
                                ))}
                            </select>
                          </label>
                        );
                      })}
                    </div>
                  )}
                </section>
              );
            })}
          </div>
        </>
      )}
    </Modal>
  );
}
