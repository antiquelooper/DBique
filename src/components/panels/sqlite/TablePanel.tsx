import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { type TextKey, useT } from "../../../lib/i18n";
import { pressed, shortcutFree, tip, useKeymap } from "../../../lib/keymap";
import { confirmProduction } from "../../../lib/protect";
import type {
  MysqlTableDef,
  SqliteTableColumn,
  SqliteTableDef,
  SqliteTableDetails,
} from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import {
  buildDesired,
  describeChanges,
  type EditState,
  isDirty,
  startEdit,
} from "../mysql/alter";
import { ExactCount, panelStyle, useLoad } from "../mysql/common";
import { ColumnsEditor, IndexesEditor } from "../mysql/TableEditor";
import { fromEditable, toEditable } from "./alter";

const KIND: Record<SqliteTableDetails["kind"], TextKey> = {
  table: "panels.table.badgeTable",
  view: "panels.table.badgeView",
  virtual: "sqlitetable.kindVirtual",
};

/** What a list with nothing in it shows instead of a table with no rows. */
function None({ text }: { text: string }) {
  return <p className="my-note">{text}</p>;
}

/** The table as the edit mode works on it: what was loaded, in SQLite's form and the editor's. */
interface Editing {
  def: SqliteTableDef;
  loaded: MysqlTableDef;
  initial: EditState;
  state: EditState;
}

/**
 * Table info of a SQLite table or view: columns, indexes, foreign keys, triggers and the DDL as
 * the file stores it. A view or virtual table has only columns and DDL. Edit turns a table's
 * columns and indexes into inputs and applies them in one transaction.
 */
export function TablePanel({
  conn,
  db = "main",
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
      table
        ? api.sqliteTableDetails(conn.id, db, table)
        : Promise.resolve(null),
    [conn.id, db, table],
  );
  const { data, error, loading, reload } = useLoad(load);
  const [edit, setEdit] = useState<Editing | null>(null);
  const [busy, setBusy] = useState(false);
  useKeymap();

  const dirty = edit !== null && isDirty(edit.state, edit.loaded);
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
    if (busy) return;
    setBusy(true);
    try {
      const def = await api.sqliteTableDef(conn.id, db, table);
      const loaded = toEditable(def);
      const state = startEdit(loaded);
      setEdit({ def, loaded, initial: state, state });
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
    if (!edit || busy || !dirty) return;
    setBusy(true);
    try {
      const desired = fromEditable(
        buildDesired(edit.state, edit.loaded),
        edit.def.options,
      );
      const preview = await api.sqliteAlterPreview(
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
            {t("sqlitetable.alterText")}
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
      await api.sqliteAlterApply(conn.id, db, table, edit.def, desired);
      setEdit(null);
      host.notify(t("sqlitetable.altered", { table }));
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
      if (shortcutFree(e) && pressed(e, "common.applyEdits", "sqlite")) {
        e.preventDefault();
        void reviewRef.current();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, editing, dirty]);

  const changes = edit ? describeChanges(edit.state, edit.loaded) : [];

  return (
    <div className="my-panel" style={panelStyle(font)}>
      <div className="my-head">
        <div className="my-bar">
          <span className="my-title">{table}</span>
          {data && <span className="my-badge">{t(KIND[data.kind])}</span>}
          {data?.withoutRowid && (
            <span className="my-badge">WITHOUT ROWID</span>
          )}
          {data?.strict && <span className="my-badge">STRICT</span>}
          {editing && (
            <span className="my-badge key">
              {t("panels.table.badgeEditing")}
            </span>
          )}
          {data && (
            <ExactCount
              data={data}
              count={() => api.sqliteCountRows(conn.id, db, table)}
              host={host}
            />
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
          {data?.kind === "table" && !editing && (
            <button
              type="button"
              className="btn compact ghost"
              disabled={busy || conn.readOnly}
              title={t(
                conn.readOnly ? "conn.badge.roTitle" : "sqlitetable.editTitle",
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
                sqlite
              />
            ) : (
              <Columns columns={data.columns} />
            )}
          </section>

          {data.kind === "table" && (
            <>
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
                    sqlite
                  />
                ) : (
                  <Indexes data={data} />
                )}
              </section>

              <section className="my-section">
                <h3>
                  {t("panels.table.referencesHead", {
                    n: data.foreignKeys.length,
                  })}
                </h3>
                <ForeignKeys data={data} />
              </section>

              <section className="my-section">
                <h3>
                  {t("sqlitetable.triggersHead", { n: data.triggers.length })}
                </h3>
                <Triggers data={data} />
              </section>
            </>
          )}

          <section className="my-section">
            <h3>DDL</h3>
            <pre className="my-pre">{data.ddl}</pre>
          </section>
        </div>
      )}
    </div>
  );
}

function Columns({ columns }: { columns: SqliteTableColumn[] }) {
  const t = useT();
  // A key of several columns numbers them in key order.
  const composite = columns.filter((c) => c.primaryKey > 0).length > 1;
  return (
    <table className="my-table">
      <thead>
        <tr>
          <th>{t("panels.table.colName")}</th>
          <th>{t("panels.table.colType")}</th>
          <th>{t("sqlitetable.colNotNull")}</th>
          <th>{t("panels.table.colDefault")}</th>
          <th>{t("panels.table.colExtra")}</th>
        </tr>
      </thead>
      <tbody>
        {columns.map((c) => (
          <tr key={c.name}>
            <td className="mono">
              {c.name}{" "}
              {c.primaryKey > 0 && (
                <span className="my-badge key">
                  {t("sqlitetable.pk")}
                  {composite && ` ${c.primaryKey}`}
                </span>
              )}
            </td>
            <td className="mono">{c.dataType}</td>
            <td>{c.notNull ? t("panels.table.yes") : t("panels.table.no")}</td>
            <td className="mono">{c.default}</td>
            <td>
              {c.generated === "virtual"
                ? t("sqlitetable.generatedVirtual")
                : c.generated === "stored"
                  ? t("sqlitetable.generatedStored")
                  : c.hidden && t("sqlitetable.hidden")}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function Indexes({ data }: { data: SqliteTableDetails }) {
  const t = useT();
  if (data.indexes.length === 0) {
    return <None text={t("panels.table.noIndexes")} />;
  }
  return (
    <table className="my-table">
      <thead>
        <tr>
          <th>{t("panels.table.colName")}</th>
          <th>{t("panels.table.colUnique")}</th>
          <th>{t("panels.table.colColumns")}</th>
          <th>{t("sqlitetable.colPartial")}</th>
        </tr>
      </thead>
      <tbody>
        {data.indexes.map((i) => (
          <tr key={i.name}>
            <td className="mono">
              {i.name}{" "}
              {i.origin === "pk" && (
                <span className="my-badge key">{t("sqlitetable.pk")}</span>
              )}
            </td>
            <td>{i.unique ? t("panels.table.yes") : t("panels.table.no")}</td>
            <td className="mono">
              {i.columns
                .map(
                  (c) =>
                    `${c.name ?? t("sqlitetable.expression")}${c.desc ? " DESC" : ""}`,
                )
                .join(", ")}
            </td>
            <td>{i.partial ? t("panels.table.yes") : t("panels.table.no")}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function ForeignKeys({ data }: { data: SqliteTableDetails }) {
  const t = useT();
  if (data.foreignKeys.length === 0) {
    return <None text={t("panels.table.noForeignKeys")} />;
  }
  return (
    <table className="my-table">
      <thead>
        <tr>
          <th>{t("panels.table.colColumns")}</th>
          <th>{t("panels.table.colReferences")}</th>
          <th>{t("panels.table.colRules")}</th>
        </tr>
      </thead>
      <tbody>
        {data.foreignKeys.map((k) => (
          <tr key={`${k.columns.join("\0")}\0${k.refTable}`}>
            <td className="mono">{k.columns.join(", ")}</td>
            <td className="mono">
              {k.refTable}
              {/* No columns: the parent's primary key. */}
              {k.refColumns.length > 0 && ` (${k.refColumns.join(", ")})`}
            </td>
            <td>
              ON UPDATE {k.onUpdate} · ON DELETE {k.onDelete}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function Triggers({ data }: { data: SqliteTableDetails }) {
  const t = useT();
  if (data.triggers.length === 0) {
    return <None text={t("sqlitetable.noTriggers")} />;
  }
  return (
    <table className="my-table">
      <thead>
        <tr>
          <th>{t("panels.table.colName")}</th>
          <th>{t("sqlitetable.colDefinition")}</th>
        </tr>
      </thead>
      <tbody>
        {data.triggers.map((g) => (
          <tr key={g.name}>
            <td className="mono">{g.name}</td>
            <td className="mono">{g.definition}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}
