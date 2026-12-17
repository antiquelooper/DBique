import { useEffect, useRef, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { pressed, shortcutFree, tip, useKeymap } from "../../../lib/keymap";
import { confirmProduction } from "../../../lib/protect";
import type { SqliteTableOptions } from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import {
  addColumn,
  buildDesired,
  describeChanges,
  type EditState,
  setColumn,
  setPk,
  startEdit,
} from "../mysql/alter";
import { panelStyle } from "../mysql/common";
import { ColumnsEditor, IndexesEditor } from "../mysql/TableEditor";
import { fromEditable, toEditable } from "./alter";

/** A table with nothing in it: every column and index of the form is new. */
const EMPTY = toEditable({
  columns: [],
  primaryKey: [],
  indexes: [],
  options: { strict: false, withoutRowid: false },
  sql: "",
  triggers: [],
});

const NOTHING = startEdit(EMPTY);

/** What the form starts as: an `id` key column, which SQLite numbers itself. */
function starter(): EditState {
  const s = addColumn(NOTHING, null, "INTEGER");
  const { uid } = s.columns[0];
  return setPk(
    setColumn(s, uid, { name: "id", default: { kind: "none" } }),
    uid,
    true,
  );
}

const STARTER = starter();
const STARTER_DESIRED = JSON.stringify(buildDesired(STARTER, EMPTY));
const NO_OPTIONS: SqliteTableOptions = { strict: false, withoutRowid: false };

/**
 * New SQLite table: the structure editor of Table info on an empty table, with STRICT and
 * WITHOUT ROWID. Reviewed as CREATE TABLE (and CREATE INDEX) statements, then run.
 */
export function NewTablePanel({
  conn,
  db = "main",
  host,
  font,
  active,
  onDirty,
}: PanelProps) {
  const t = useT();
  const [name, setName] = useState("");
  const [state, setState] = useState(STARTER);
  const [options, setOptions] = useState(NO_OPTIONS);
  const [busy, setBusy] = useState(false);
  useKeymap();

  const table = name.trim();
  const edited = buildDesired(state, EMPTY);
  const dirty =
    table !== "" ||
    options.strict ||
    options.withoutRowid ||
    JSON.stringify(edited) !== STARTER_DESIRED;
  const dirtyRef = useRef(onDirty);
  dirtyRef.current = onDirty;
  useEffect(() => dirtyRef.current?.(dirty), [dirty]);
  useEffect(() => () => dirtyRef.current?.(false), []);

  const reset = () => {
    setName("");
    setState(STARTER);
    setOptions(NO_OPTIONS);
  };

  const review = async () => {
    if (busy || table === "") return;
    setBusy(true);
    try {
      const def = fromEditable(edited, options);
      const sql = await api.sqliteCreateTablePreview(conn.id, db, table, def);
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
      await api.sqliteCreateTable(conn.id, db, table, def);
      host.notify(t("sqlitetable.created", { table }));
      host.refresh(conn.id, db);
      // Same tab as the table menu's Table info. This tab stays, as a blank form.
      const shown = db === "main" ? table : `${db}.${table}`;
      host.openPanel({
        connId: conn.id,
        db,
        panel: "sqlite.table",
        title: shown,
        key: shown,
        props: { table },
      });
      reset();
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
      if (shortcutFree(e) && pressed(e, "common.applyEdits", "sqlite")) {
        e.preventDefault();
        void reviewRef.current();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, table]);

  const changes = describeChanges(state, EMPTY);

  return (
    <div className="my-panel" style={panelStyle(font)}>
      <div className="my-head">
        <div className="my-bar">
          <span className="my-title">
            {t("panels.newTable.title", {
              db: db === "main" ? conn.name : `${conn.name}.${db}`,
            })}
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
            onClick={reset}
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
            <dt>{t("sqlitetable.options")}</dt>
            <dd>
              <label className="my-toggle" title={t("sqlitetable.strictTip")}>
                <input
                  type="checkbox"
                  checked={options.strict}
                  onChange={(e) =>
                    setOptions({ ...options, strict: e.target.checked })
                  }
                />
                STRICT
              </label>{" "}
              <label
                className="my-toggle"
                title={t("sqlitetable.withoutRowidTip")}
              >
                <input
                  type="checkbox"
                  checked={options.withoutRowid}
                  onChange={(e) =>
                    setOptions({ ...options, withoutRowid: e.target.checked })
                  }
                />
                WITHOUT ROWID
              </label>
            </dd>
          </dl>
        </section>

        <section className="my-section">
          <h3>{t("panels.table.columnsHead", { n: state.columns.length })}</h3>
          <ColumnsEditor
            state={state}
            initial={NOTHING}
            update={setState}
            sqlite
          />
        </section>

        <section className="my-section">
          <h3>{t("panels.table.indexesHead", { n: state.indexes.length })}</h3>
          <IndexesEditor
            state={state}
            initial={NOTHING}
            update={setState}
            sqlite
          />
        </section>
      </div>
    </div>
  );
}
