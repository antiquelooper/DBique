import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { pressed, shortcutFree, tip, useKeymap } from "../../../lib/keymap";
import { confirmProduction } from "../../../lib/protect";
import type { MysqlTableDef } from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import {
  addColumn,
  buildDesired,
  describeChanges,
  type EditState,
  setColumn,
  setPk,
  startEdit,
} from "./alter";
import { panelStyle, useLoad } from "./common";
import { ColumnsEditor, IndexesEditor, OptionsEditor } from "./TableEditor";

/** A table with nothing in it: every column and index of the form is new, and unset options are the server's defaults. */
const EMPTY: MysqlTableDef = {
  columns: [],
  primaryKey: [],
  indexes: [],
  options: {
    engine: null,
    collation: null,
    comment: "",
    autoIncrement: null,
    convert: false,
  },
};

const NOTHING = startEdit(EMPTY);

/** What the form starts as: an `id` key column. */
function starter(): EditState {
  const s = addColumn(NOTHING, null);
  const { uid } = s.columns[0];
  return setPk(
    setColumn(s, uid, {
      name: "id",
      columnType: "int",
      nullable: false,
      default: { kind: "none" },
      autoIncrement: true,
    }),
    uid,
    true,
  );
}

const STARTER = starter();
const STARTER_DESIRED = JSON.stringify(buildDesired(STARTER, EMPTY));

/**
 * New table: the structure editor of Table info on an empty table.
 * The result is reviewed as one CREATE TABLE statement and then run.
 */
export function NewTablePanel({
  conn,
  db,
  host,
  font,
  active,
  onDirty,
}: PanelProps) {
  const t = useT();
  const [name, setName] = useState("");
  const [state, setState] = useState(STARTER);
  const [busy, setBusy] = useState(false);
  useKeymap();
  const loadCharsets = useCallback(() => api.mysqlCharsets(conn.id), [conn.id]);
  const { data: charsets, error } = useLoad(loadCharsets);

  const table = name.trim();
  const desired = buildDesired(state, EMPTY);
  const dirty = table !== "" || JSON.stringify(desired) !== STARTER_DESIRED;
  const dirtyRef = useRef(onDirty);
  dirtyRef.current = onDirty;
  useEffect(() => dirtyRef.current?.(dirty), [dirty]);
  useEffect(() => () => dirtyRef.current?.(false), []);

  const review = async () => {
    if (!db || busy || table === "") return;
    setBusy(true);
    try {
      const sql = await api.mysqlCreateTablePreview(
        conn.id,
        db,
        table,
        desired,
      );
      const ok = await host.confirm({
        title: t("panels.newTable.confirmTitle", { table }),
        message: (
          <>
            {t("panels.newTable.confirmText")}
            <pre className="edit-preview">{sql}</pre>
          </>
        ),
        confirmLabel: t("panels.newTable.create"),
        danger: false,
      });
      if (!ok) return;
      if (
        !(await confirmProduction(
          host,
          conn,
          t("conn.write.createTable", { table }),
        ))
      ) {
        return;
      }
      await api.mysqlCreateTable(conn.id, db, table, desired);
      host.notify(t("panels.newTable.created", { db, table }));
      host.refresh(conn.id, db);
      // Same tab as the table menu's Table info. This tab stays, as a blank form.
      host.openPanel({
        connId: conn.id,
        db,
        panel: "mysql.table",
        title: table,
        key: `${db}.${table}`,
        props: { table },
      });
      setName("");
      setState(STARTER);
    } catch (e) {
      host.notify(
        t("panels.newTable.notCreated", { error: toAppError(e).message }),
        "error",
      );
    } finally {
      setBusy(false);
    }
  };
  const reviewRef = useRef(review);
  reviewRef.current = review;

  useEffect(() => {
    if (!active || table === "") return;
    const onKey = (e: KeyboardEvent) => {
      if (shortcutFree(e) && pressed(e, "common.applyEdits", conn.kind)) {
        e.preventDefault();
        void reviewRef.current();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, table, conn.kind]);

  const changes = describeChanges(state, EMPTY);

  return (
    <div className="my-panel" style={panelStyle(font)}>
      <div className="my-head">
        <div className="my-bar">
          <span className="my-title">
            {t("panels.newTable.title", { db: db ?? "" })}
          </span>
        </div>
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
            onClick={() => {
              setName("");
              setState(STARTER);
            }}
          >
            {t("common.discard")}
          </button>
          <button
            type="button"
            className="btn compact primary"
            disabled={busy || table === ""}
            title={tip(t("keymap.tipReview"), "common.applyEdits")}
            onClick={() => void review()}
          >
            {t("panels.newTable.review")}
          </button>
        </div>
      </div>
      {error && <ErrorBox error={error} />}
      <div className="my-body">
        <section className="my-section">
          <h3>{t("panels.newTable.tableHead")}</h3>
          <dl className="my-kv">
            <dt>{t("panels.table.colName")}</dt>
            <dd>
              <input
                type="text"
                className="my-in mono"
                aria-label={t("panels.newTable.name")}
                value={name}
                spellCheck={false}
                required
                // biome-ignore lint/a11y/noAutofocus: the name is the first thing to type.
                autoFocus
                onChange={(e) => setName(e.target.value)}
              />
            </dd>
            <OptionsEditor
              options={state.options}
              // A new table has no collation to convert from.
              loaded={state.options}
              collations={charsets?.flatMap((c) => c.collations) ?? []}
              update={setState}
            />
          </dl>
        </section>

        <section className="my-section">
          <h3>
            {t("panels.table.columnsHead", {
              n: state.columns.length,
            })}
          </h3>
          <ColumnsEditor state={state} initial={NOTHING} update={setState} />
        </section>

        <section className="my-section">
          <h3>{t("panels.table.indexesHead", { n: state.indexes.length })}</h3>
          <IndexesEditor state={state} initial={NOTHING} update={setState} />
        </section>
      </div>
    </div>
  );
}
