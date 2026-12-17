import { useEffect, useMemo, useState } from "react";
import { api } from "../../../lib/api";
import type { Host } from "../../../lib/host";
import { type TextKey, useT } from "../../../lib/i18n";
import { confirmProduction } from "../../../lib/protect";
import type {
  AppError,
  PgNote,
  PgSchemaModel,
  PgSyncItem,
  PgSyncPlan,
  PgSyncReport,
  SqliteSchemaModel,
} from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { LANGUAGE } from "../../../monaco";
import { CodePreview } from "../../CodePreview";
import { Icon } from "../../Icon";
import { ErrorBox, Modal } from "../../Modal";
import type { Side } from "../mysql/SchemaDiff";

type Model = PgSchemaModel | SqliteSchemaModel;
type Models = { a: Model; b: Model };

/** The backend calls of an engine's sync. Methods, so each engine's calls take the models it loaded. */
interface SyncApi {
  load(side: Side): Promise<Model>;
  plan(a: Model, b: Model): Promise<PgSyncPlan>;
  sql(a: Model, b: Model, selected: string[]): Promise<string>;
  apply(
    id: string,
    requestId: string,
    a: Model,
    b: Model,
    selected: string[],
  ): Promise<PgSyncReport>;
  /** What the sync leaves alone. */
  notSynced: TextKey;
  /** What the user types to confirm a sync of B. */
  typed(side: Side): string;
}

const ENGINES: Record<"postgres" | "sqlite", SyncApi> = {
  postgres: {
    load: (s) => api.postgresSchemaModel(s.conn.id, s.db, s.schema ?? ""),
    plan: api.postgresSyncPlan,
    sql: api.postgresSyncSql,
    apply: api.postgresSyncApply,
    notSynced: "pgsync.notSynced",
    typed: (s) => s.schema ?? "",
  },
  sqlite: {
    load: (s) => api.sqliteSchemaModel(s.conn.id, s.db),
    plan: api.sqliteSyncPlan,
    sql: api.sqliteSyncSql,
    apply: api.sqliteSyncApply,
    notSynced: "sqlitedb.notSynced",
    // Every SQLite connection has a `main`: its connection names it.
    typed: (s) => (s.db === "main" ? s.conn.name : s.db),
  },
};

const NOTE_KEYS: Record<PgNote["code"], TextKey> = {
  partition: "pgsync.note.partition",
  partitioned: "pgsync.note.partitioned",
  foreignTable: "pgsync.note.foreignTable",
  indexUnreadable: "pgsync.note.indexUnreadable",
  dropTable: "pgsync.note.dropTable",
  dropColumn: "pgsync.note.dropColumn",
  recreateColumn: "pgsync.note.recreateColumn",
  addNotNull: "pgsync.note.addNotNull",
  narrowType: "pgsync.note.narrowType",
  changeType: "pgsync.note.changeType",
  dropConstraint: "pgsync.note.dropConstraint",
  dropIndex: "pgsync.note.dropIndex",
  dropSequence: "pgsync.note.dropSequence",
  dropMatview: "pgsync.note.dropMatview",
  dropView: "pgsync.note.dropView",
  viewAgain: "pgsync.note.viewAgain",
  viewsAgain: "pgsync.note.viewsAgain",
  virtualTable: "pgsync.note.virtualTable",
  tableUnreadable: "pgsync.note.tableUnreadable",
  dropTrigger: "pgsync.note.dropTrigger",
  notNull: "pgsync.note.notNull",
};

/**
 * What it takes to make B (right) like A (left), as items to tick, for PostgreSQL schemas and
 * SQLite databases. Review & apply shows the exact script, then runs it on B in one transaction;
 * Open in query tab and Copy SQL only hand the script over. Same layout as MySQL's sync dialog.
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
  const [models, setModels] = useState<Models | null>(null);
  const [plan, setPlan] = useState<PgSyncPlan | null>(null);
  // What the user ticked or cleared; the rest follows the default: checked unless destructive.
  const [picked, setPicked] = useState<Record<string, boolean>>({});
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);
  // What the last apply did; kept apart from `error` so reading B again does not wipe it.
  const [result, setResult] = useState<PgSyncReport | null>(null);
  const [applyError, setApplyError] = useState<AppError | null>(null);
  // The request id of the apply running now: Cancel stops it instead of closing the dialog.
  const [applying, setApplying] = useState<string | null>(null);
  // Bumped after an apply: A and B are read again.
  const [reads, setReads] = useState(0);
  const engine = ENGINES[right.conn.kind === "sqlite" ? "sqlite" : "postgres"];
  const nameB = engine.typed(right);

  // biome-ignore lint/correctness/useExhaustiveDependencies: `reads` only re-triggers the fetch.
  useEffect(() => {
    let live = true;
    Promise.all([engine.load(left), engine.load(right)]).then(
      ([a, b]) => {
        if (!live) return;
        setModels({ a, b });
        engine.plan(a, b).then(
          (p) => {
            if (!live) return;
            setPlan(p);
            setError(null);
          },
          (e) => live && setError(toAppError(e)),
        );
      },
      (e) => live && setError(toAppError(e)),
    );
    return () => {
      live = false;
    };
  }, [
    left.conn.id,
    left.db,
    left.schema,
    right.conn.id,
    right.db,
    right.schema,
    reads,
  ]);

  const on = (i: PgSyncItem) => picked[i.id] ?? !i.destructive;
  const items = plan?.items ?? [];
  const chosen = items.filter(on).length;
  const groups = useMemo(() => {
    const map = new Map<string, PgSyncItem[]>();
    for (const i of plan?.items ?? []) {
      const key = `${i.object}\0${i.name}`;
      const list = map.get(key);
      if (list) list.push(i);
      else map.set(key, [i]);
    }
    return [...map.values()];
  }, [plan]);

  const title = ({ object, name }: PgSyncItem) =>
    object === "view"
      ? t("menus.syncViewName", { table: name })
      : object === "sequence"
        ? t("pgsync.sequenceName", { table: name })
        : object === "trigger"
          ? t("pgsync.triggerName", { table: name })
          : name;

  /** What a group says about its object: it is new, or gone from A, or changed. */
  const badge = (list: PgSyncItem[]) =>
    list.some((i) => i.kind === "create")
      ? t("menus.syncOnlyA")
      : list.some((i) => i.kind === "drop")
        ? t("menus.syncOnlyB")
        : t("menus.syncDiffers");

  const tick = (list: PgSyncItem[], value: boolean) =>
    setPicked((p) => ({
      ...p,
      ...Object.fromEntries(list.map((i) => [i.id, value])),
    }));

  const ticked = () => items.filter(on).map((i) => i.id);
  const said = (note: PgNote) => t(NOTE_KEYS[note.code], note.params);

  /** Hands the script of the ticked items to `use` (the clipboard, a query tab); nothing runs. */
  const take = (use: (sql: string) => void) => async () => {
    if (!models || !plan || chosen === 0) return;
    setBusy(true);
    setError(null);
    try {
      use(await engine.sql(models.a, models.b, ticked()));
    } catch (e) {
      setError(toAppError(e));
    } finally {
      setBusy(false);
    }
  };

  const review = async () => {
    if (!models || !plan || chosen === 0 || busy) return;
    const list = items.filter(on);
    const destructive = list.some((i) => i.destructive);
    let ran = false;
    setBusy(true);
    setError(null);
    setResult(null);
    setApplyError(null);
    try {
      const ids = list.map((i) => i.id);
      const sql = await engine.sql(models.a, models.b, ids);
      const ok = await host.confirm({
        title: t("menus.syncConfirmTitle", { target: rightLabel }),
        message: (
          <>
            {t("pgsync.confirmText", { target: rightLabel })}
            {destructive && (
              <strong> {t("menus.syncConfirmDestructive")}</strong>
            )}
            <CodePreview text={sql} language={LANGUAGE[right.conn.kind]} />
          </>
        ),
        confirmLabel: t("menus.syncApply"),
        danger: destructive,
        // What is destroyed is named. Production B always asks.
        typed: destructive || right.conn.production ? nameB : undefined,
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
        await engine.apply(right.conn.id, requestId, models.a, models.b, ids),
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
      <p className="sync-note">{t(engine.notSynced)}</p>
      {error && <ErrorBox error={error} />}
      {applyError && <ErrorBox error={applyError} />}
      {result?.stale && (
        <div className="error-box sync-result" role="alert">
          <span>{t("pgsync.stale", { target: rightLabel })}</span>
        </div>
      )}
      {result &&
        !result.stale &&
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
            <span>{t("pgsync.rolledBack")}</span>
          </div>
        ))}
      {!plan && !error && (
        <p className="placeholder sync-lead">{t("common.loading")}</p>
      )}
      {plan?.notes.map((note) => {
        const text = said(note);
        return (
          <p key={text} className="sync-note">
            {text}
          </p>
        );
      })}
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
              const count = list.filter(on).length;
              return (
                <section
                  key={`${list[0].object}\0${list[0].name}`}
                  className="sync-group"
                >
                  <header className="sync-group-head">
                    <label className="sync-check">
                      <input
                        type="checkbox"
                        aria-label={t("menus.syncSelectGroup", {
                          table: list[0].name,
                        })}
                        checked={count === list.length}
                        ref={(el) => {
                          if (el)
                            el.indeterminate = count > 0 && count < list.length;
                        }}
                        onChange={(e) => tick(list, e.target.checked)}
                      />
                      <strong>{title(list[0])}</strong>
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
                          title={[...i.warnings.map(said), i.sql].join("\n\n")}
                        >
                          <input
                            type="checkbox"
                            checked={on(i)}
                            onChange={(e) => tick([i], e.target.checked)}
                          />
                          <code>{i.label}</code>
                        </label>
                        {i.kind !== "drop" &&
                          i.warnings.map((w) => (
                            <p key={w.code} className="sync-item-warn">
                              {said(w)}
                            </p>
                          ))}
                      </li>
                    ))}
                  </ul>
                </section>
              );
            })}
          </div>
        </>
      )}
    </Modal>
  );
}
