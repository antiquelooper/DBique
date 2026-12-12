import {
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import { api } from "../../../lib/api";
import type { Host, PanelProps } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { pressed, shortcutFree, tip, useKeymap } from "../../../lib/keymap";
import { confirmProduction } from "../../../lib/protect";
import type {
  ForeignKeyRef,
  MysqlTableDef,
  Referrer,
  TableDetails,
} from "../../../lib/types";
import { formatBytes, toAppError } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import {
  buildDesired,
  describeChanges,
  type EditState,
  isDirty,
  startEdit,
} from "./alter";
import { panelStyle, useLoad } from "./common";
import { fmtNumber } from "./format";
import { ColumnsEditor, IndexesEditor, OptionsEditor } from "./TableEditor";

const rule = (onUpdate: string, onDelete: string) =>
  `ON UPDATE ${onUpdate} · ON DELETE ${onDelete}`;

const list = (cols: string[]) => cols.join(", ");

/** The table as the edit mode works on it: what was loaded, and the rows being changed. */
interface Editing {
  def: MysqlTableDef;
  initial: EditState;
  state: EditState;
  collations: string[];
}

/**
 * Table info: columns, indexes, foreign keys in both directions, sizes and the DDL.
 * Edit turns columns, indexes and options into inputs and applies them as one ALTER.
 */
export function TablePanel({
  conn,
  db,
  props,
  host,
  font,
  active,
  onDirty,
}: PanelProps) {
  const t = useT();
  const table = typeof props.table === "string" ? props.table : "";
  const load = useCallback(
    () =>
      db && table
        ? api.mysqlTableDetails(conn.id, db, table)
        : Promise.resolve(null),
    [conn.id, db, table],
  );
  const { data, error, loading, reload } = useLoad(load);
  const [edit, setEdit] = useState<Editing | null>(null);
  const [busy, setBusy] = useState(false);
  useKeymap();

  const dirty = edit !== null && isDirty(edit.state, edit.def);
  const dirtyRef = useRef(onDirty);
  dirtyRef.current = onDirty;
  useEffect(() => dirtyRef.current?.(dirty), [dirty]);
  useEffect(() => () => dirtyRef.current?.(false), []);

  const update = useCallback(
    (change: (s: EditState) => EditState) =>
      setEdit((e) => e && { ...e, state: change(e.state) }),
    [],
  );

  const startEditing = async () => {
    if (!db || busy) return;
    setBusy(true);
    try {
      const [def, charsets] = await Promise.all([
        api.mysqlTableDef(conn.id, db, table),
        api.mysqlCharsets(conn.id),
      ]);
      const state = startEdit(def);
      setEdit({
        def,
        initial: state,
        state,
        collations: charsets.flatMap((c) => c.collations),
      });
    } catch (e) {
      host.notify(
        t("panels.table.cannotEdit", { table, error: toAppError(e).message }),
        "error",
      );
    } finally {
      setBusy(false);
    }
  };

  const leave = async () => {
    if (
      dirty &&
      !(await host.confirm({
        title: t("panels.table.discardTitle"),
        message: t("panels.table.discardText", { table }),
        confirmLabel: t("panels.table.discardLeave"),
      }))
    ) {
      return;
    }
    setEdit(null);
  };

  const review = async () => {
    if (!edit || !db || busy || !dirty) return;
    setBusy(true);
    try {
      const desired = buildDesired(edit.state, edit.def);
      const preview = await api.mysqlAlterPreview(
        conn.id,
        db,
        table,
        edit.def,
        desired,
      );
      if (!preview.sql) {
        host.notify(t("panels.table.nothing"));
        return;
      }
      const ok = await host.confirm({
        title: t("panels.table.alterTitle", { table }),
        message: (
          <>
            {t("panels.table.alterText")}
            <pre className="edit-preview">{preview.sql}</pre>
          </>
        ),
        confirmLabel: t("common.apply"),
        danger: preview.destructive,
        typed: preview.destructive ? table : undefined,
      });
      if (!ok) return;
      if (
        !(await confirmProduction(host, conn, t("conn.write.alter", { table })))
      ) {
        return;
      }
      await api.mysqlAlterApply(conn.id, db, table, edit.def, desired);
      setEdit(null);
      host.notify(t("panels.table.altered", { db, table }));
      host.refresh(conn.id, db);
      await reload();
    } catch (e) {
      host.notify(
        t("panels.table.notApplied", { error: toAppError(e).message }),
        "error",
      );
    } finally {
      setBusy(false);
    }
  };
  const reviewRef = useRef(review);
  reviewRef.current = review;

  const editing = edit !== null;
  useEffect(() => {
    if (!active || !editing || !dirty) return;
    const onKey = (e: KeyboardEvent) => {
      if (shortcutFree(e) && pressed(e, "common.applyEdits", "mysql")) {
        e.preventDefault();
        void reviewRef.current();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, editing, dirty]);

  const changes = edit ? describeChanges(edit.state, edit.def) : [];

  return (
    <div className="my-panel" style={panelStyle(font)}>
      <div className="my-head">
        <div className="my-bar">
          <span className="my-title">
            {db}.{table}
          </span>
          {data && (
            <span className="my-badge">
              {data.kind === "VIEW"
                ? t("panels.table.badgeView")
                : t("panels.table.badgeTable")}
            </span>
          )}
          {editing && (
            <span className="my-badge key">
              {t("panels.table.badgeEditing")}
            </span>
          )}
          <span className="spacer" />
          <button
            type="button"
            className="btn compact ghost"
            disabled={!data}
            onClick={() => host.copy(data?.ddl ?? "", "DDL")}
          >
            {t("panels.table.copyDdl")}
          </button>
          <button
            type="button"
            className="btn compact ghost"
            disabled={loading || editing}
            onClick={() => void reload()}
          >
            {t("common.refresh")}
          </button>
          {data && data.kind !== "VIEW" && !editing && (
            <button
              type="button"
              className="btn compact ghost"
              disabled={busy || !db || conn.readOnly}
              title={t(
                conn.readOnly ? "conn.badge.roTitle" : "panels.table.editTitle",
              )}
              onClick={() => void startEditing()}
            >
              {t("panels.table.edit")}
            </button>
          )}
          {editing && (
            <button
              type="button"
              className="btn compact ghost"
              disabled={busy}
              onClick={() => void leave()}
            >
              {t("panels.table.exitEdit")}
            </button>
          )}
        </div>
        {edit && (
          <div className="edit-bar" role="status">
            <span>
              {changes.length > 0
                ? changes.join(" · ")
                : t("panels.table.noChanges")}
            </span>
            <span className="spacer" />
            <button
              type="button"
              className="btn compact ghost"
              disabled={busy || !dirty}
              onClick={() => setEdit({ ...edit, state: edit.initial })}
            >
              {t("common.discard")}
            </button>
            <button
              type="button"
              className="btn compact primary"
              disabled={busy || !dirty}
              title={tip(t("keymap.tipReview"), "common.applyEdits")}
              onClick={() => void review()}
            >
              {t("panels.table.review")}
            </button>
          </div>
        )}
      </div>
      {error && <ErrorBox error={error} />}
      {data && (
        <div className="my-body">
          <section className="my-section">
            <h3>{t("panels.table.summary")}</h3>
            <Summary
              data={data}
              edit={edit}
              update={update}
              count={
                <ExactCount
                  conn={conn.id}
                  db={db}
                  table={table}
                  data={data}
                  host={host}
                />
              }
            />
          </section>

          <section className="my-section">
            <h3>
              {t("panels.table.columnsHead", {
                n: edit
                  ? edit.state.columns.filter((c) => !c.dropped).length
                  : data.columns.length,
              })}
            </h3>
            {edit ? (
              <ColumnsEditor
                state={edit.state}
                initial={edit.initial}
                update={update}
              />
            ) : (
              <Columns data={data} />
            )}
            {data.columnsTruncated && !edit && (
              <p className="my-note warn">
                {t("panels.table.columnsTruncated", { n: data.columns.length })}
              </p>
            )}
          </section>

          <section className="my-section">
            <h3>
              {t("panels.table.indexesHead", {
                n: edit ? edit.state.indexes.length : data.indexes.length,
              })}
            </h3>
            {edit ? (
              <IndexesEditor
                state={edit.state}
                initial={edit.initial}
                update={update}
              />
            ) : (
              <Indexes data={data} />
            )}
          </section>

          <section className="my-section">
            <h3>
              {t("panels.table.referencesHead", { n: data.foreignKeys.length })}
            </h3>
            <ForeignKeys keys={data.foreignKeys} />
          </section>

          <section className="my-section">
            <h3>
              {t("panels.table.referencedByHead", {
                n: data.referencedBy.length,
              })}
            </h3>
            <Referrers keys={data.referencedBy} />
          </section>

          <section className="my-section">
            <h3>DDL</h3>
            <pre className="my-pre">{data.ddl}</pre>
          </section>
        </div>
      )}
    </div>
  );
}

/** The exact COUNT(*) next to the estimate: a full scan, so only on request. A reload drops it. */
function ExactCount({
  conn,
  db,
  table,
  data,
  host,
}: {
  conn: string;
  db: string | undefined;
  table: string;
  data: TableDetails;
  host: Host;
}) {
  const t = useT();
  const [exact, setExact] = useState<{
    of: TableDetails;
    rows: number;
  } | null>(null);
  const [busy, setBusy] = useState(false);
  const run = async () => {
    if (!db) return;
    setBusy(true);
    try {
      setExact({ of: data, rows: await api.mysqlCountRows(conn, db, table) });
    } catch (e) {
      host.notify(
        t("menus.countFailed", { error: toAppError(e).message }),
        "error",
      );
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <button
        type="button"
        className="btn compact ghost"
        title={t("menus.countRowsTitle")}
        disabled={busy}
        onClick={run}
      >
        {busy ? t("menus.countingRows") : t("menus.countRows")}
      </button>
      {exact?.of === data && <strong> {fmtNumber(exact.rows)}</strong>}
    </>
  );
}

function Summary({
  data,
  edit,
  update,
  count,
}: {
  data: TableDetails;
  edit: Editing | null;
  update: (change: (s: EditState) => EditState) => void;
  count: ReactNode;
}) {
  const t = useT();
  return (
    <dl className="my-kv">
      <dt>{t("panels.table.rowsEstimate")}</dt>
      <dd>
        {fmtNumber(data.rowsEstimate)} {count}
      </dd>
      <dt>{t("panels.table.dataSize")}</dt>
      <dd>{formatBytes(data.dataBytes)}</dd>
      <dt>{t("panels.table.indexSize")}</dt>
      <dd>{formatBytes(data.indexBytes)}</dd>
      {edit ? (
        <OptionsEditor
          options={edit.state.options}
          loaded={edit.def.options}
          collations={edit.collations}
          update={update}
        />
      ) : (
        <>
          <dt>{t("panels.table.engine")}</dt>
          <dd>{data.engine ?? "–"}</dd>
          <dt>{t("panels.table.collation")}</dt>
          <dd>{data.collation ?? "–"}</dd>
          <dt>{t("panels.table.autoIncrement")}</dt>
          <dd>{fmtNumber(data.autoIncrement)}</dd>
        </>
      )}
      <dt>{t("panels.table.created")}</dt>
      <dd>{data.created ?? "–"}</dd>
      <dt>{t("panels.table.updated")}</dt>
      <dd>{data.updated ?? "–"}</dd>
      {data.comment && !edit && (
        <>
          <dt>{t("panels.table.comment")}</dt>
          <dd>{data.comment}</dd>
        </>
      )}
    </dl>
  );
}

function Columns({ data }: { data: TableDetails }) {
  const t = useT();
  return (
    <table className="my-table">
      <thead>
        <tr>
          <th>{t("panels.table.colName")}</th>
          <th>{t("panels.table.colType")}</th>
          <th>{t("panels.table.colNull")}</th>
          <th>{t("panels.table.colDefault")}</th>
          <th>{t("panels.table.colKey")}</th>
          <th>{t("panels.table.colExtra")}</th>
          <th>{t("panels.table.comment")}</th>
        </tr>
      </thead>
      <tbody>
        {data.columns.map((c) => (
          <tr key={c.name}>
            <td className="mono">{c.name}</td>
            <td className="mono">{c.columnType}</td>
            <td>{c.nullable ? t("panels.table.yes") : t("panels.table.no")}</td>
            <td className="mono">
              {c.default === null ? (
                <span className="muted">NULL</span>
              ) : (
                c.default
              )}
            </td>
            <td>{c.key && <span className="my-badge key">{c.key}</span>}</td>
            <td>{c.extra}</td>
            <td>{c.comment}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function Indexes({ data }: { data: TableDetails }) {
  const t = useT();
  return (
    <table className="my-table">
      <thead>
        <tr>
          <th>{t("panels.table.colName")}</th>
          <th>{t("panels.table.colUnique")}</th>
          <th>{t("panels.table.colType")}</th>
          <th>{t("panels.table.colColumns")}</th>
          <th>{t("panels.table.comment")}</th>
        </tr>
      </thead>
      <tbody>
        {data.indexes.map((i) => (
          <tr key={i.name}>
            <td className="mono">{i.name}</td>
            <td>{i.unique ? t("panels.table.yes") : t("panels.table.no")}</td>
            <td>{i.indexType}</td>
            <td className="mono">{list(i.columns)}</td>
            <td>{i.comment}</td>
          </tr>
        ))}
        {data.indexes.length === 0 && (
          <tr>
            <td className="empty" colSpan={5}>
              {t("panels.table.noIndexes")}
            </td>
          </tr>
        )}
      </tbody>
    </table>
  );
}

function ForeignKeys({ keys }: { keys: ForeignKeyRef[] }) {
  const t = useT();
  return (
    <table className="my-table">
      <thead>
        <tr>
          <th>{t("panels.table.colName")}</th>
          <th>{t("panels.table.colColumns")}</th>
          <th>{t("panels.table.colReferences")}</th>
          <th>{t("panels.table.colRules")}</th>
        </tr>
      </thead>
      <tbody>
        {keys.map((k) => (
          <tr key={k.name}>
            <td className="mono">{k.name}</td>
            <td className="mono">{list(k.columns)}</td>
            <td className="mono">
              {k.refSchema}.{k.refTable} ({list(k.refColumns)})
            </td>
            <td>{rule(k.onUpdate, k.onDelete)}</td>
          </tr>
        ))}
        {keys.length === 0 && (
          <tr>
            <td className="empty" colSpan={4}>
              {t("panels.table.noForeignKeys")}
            </td>
          </tr>
        )}
      </tbody>
    </table>
  );
}

function Referrers({ keys }: { keys: Referrer[] }) {
  const t = useT();
  return (
    <table className="my-table">
      <thead>
        <tr>
          <th>{t("panels.table.colName")}</th>
          <th>{t("panels.table.colTable")}</th>
          <th>{t("panels.table.colColumns")}</th>
          <th>{t("panels.table.colPointsAt")}</th>
          <th>{t("panels.table.colRules")}</th>
        </tr>
      </thead>
      <tbody>
        {keys.map((k) => (
          <tr key={`${k.schema}.${k.table}.${k.name}`}>
            <td className="mono">{k.name}</td>
            <td className="mono">
              {k.schema}.{k.table}
            </td>
            <td className="mono">{list(k.columns)}</td>
            <td className="mono">{list(k.refColumns)}</td>
            <td>{rule(k.onUpdate, k.onDelete)}</td>
          </tr>
        ))}
        {keys.length === 0 && (
          <tr>
            <td className="empty" colSpan={5}>
              {t("panels.table.noReferrers")}
            </td>
          </tr>
        )}
      </tbody>
    </table>
  );
}
