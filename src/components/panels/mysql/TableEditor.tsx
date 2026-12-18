import { useEffect, useId, useRef, useState } from "react";
import { type TextKey, useT } from "../../../lib/i18n";
import { isDeleteKey } from "../../../lib/keymap";
import type {
  MysqlColumnDefault,
  MysqlIndexKind,
  MysqlTableOptions,
} from "../../../lib/types";
import { Icon } from "../../Icon";
import {
  addColumn,
  currentTimestampFor,
  droppedUses,
  type EditColumn,
  type EditIndex,
  type EditIndexPart,
  type EditState,
  type IndexDraft,
  indexNameFor,
  moveColumn,
  saveIndex,
  setColumn,
  setNullable,
  setOptions,
  setPk,
  toggleDropColumn,
  toggleDropIndex,
  withDefaultKind,
} from "./alter";
import {
  joinType,
  joinValues,
  listsType,
  pickType,
  showsArgs,
  splitType,
  splitValues,
  TYPE_GROUPS,
  takesValues,
} from "./columnType";

/** Changes the edit state; the panel applies it to its latest state. */
type Update = (change: (s: EditState) => EditState) => void;

const ENGINES = ["InnoDB", "MyISAM", "MEMORY", "ARCHIVE", "CSV"];

/** Types `AUTO_INCREMENT` and `ON UPDATE CURRENT_TIMESTAMP` apply to (the name may carry `unsigned`). */
const INTEGER = /^(tiny|small|medium|big)?int(eger)?\b/;
const TIMESTAMP = /^(datetime|timestamp)\b/;
/** Spatial types: the ones that take an SRID. */
const SPATIAL =
  /^(geometry|point|linestring|polygon|multipoint|multilinestring|multipolygon|geometrycollection|geomcollection)\b/i;

const DEFAULT_KINDS: [MysqlColumnDefault["kind"], TextKey][] = [
  ["none", "panels.edit.defaultNone"],
  ["null", "panels.edit.defaultNull"],
  ["literal", "panels.edit.defaultValue"],
  ["expr", "panels.edit.defaultExpr"],
];

const INDEX_KINDS: [MysqlIndexKind, string][] = [
  ["index", "INDEX"],
  ["unique", "UNIQUE"],
  ["fulltext", "FULLTEXT"],
];

/** Common SQLite declared types; any other is typed in. */
const SQLITE_TYPES = [
  "INTEGER",
  "TEXT",
  "REAL",
  "BLOB",
  "NUMERIC",
  "ANY",
  "BOOLEAN",
  "DATE",
  "DATETIME",
  "VARCHAR(255)",
];

/** The Default cell: what kind of default, and its text for a value or an expression. */
function DefaultCell({
  column: c,
  sqlite,
  update,
}: {
  column: EditColumn;
  sqlite: boolean;
  update: Update;
}) {
  const d = c.def.default;
  const off = c.dropped || c.def.generated !== null;
  const t = useT();
  return (
    <div className="my-default">
      <select
        className="my-in"
        aria-label={t("panels.edit.defaultOf", { name: c.def.name })}
        value={d.kind}
        disabled={off}
        onChange={(e) =>
          update((s) =>
            setColumn(s, c.uid, {
              default: withDefaultKind(
                e.target.value as MysqlColumnDefault["kind"],
                d,
              ),
            }),
          )
        }
      >
        {DEFAULT_KINDS.map(([kind, label]) => (
          <option
            key={kind}
            value={kind}
            disabled={kind === "null" && !c.def.nullable}
          >
            {t(label)}
          </option>
        ))}
      </select>
      {(d.kind === "literal" || d.kind === "expr") && (
        <input
          type="text"
          className="my-in mono"
          aria-label={t(
            d.kind === "expr"
              ? "panels.edit.defaultExprOf"
              : "panels.edit.defaultValueOf",
            { name: c.def.name },
          )}
          placeholder={
            d.kind === "expr"
              ? sqlite
                ? "CURRENT_TIMESTAMP, 0, (random())"
                : "CURRENT_TIMESTAMP, UUID(), (1+1)"
              : t("panels.edit.empty")
          }
          value={d.value}
          spellCheck={false}
          disabled={off}
          onChange={(e) =>
            update((s) =>
              setColumn(s, c.uid, {
                default: { kind: d.kind, value: e.target.value },
              }),
            )
          }
        />
      )}
    </div>
  );
}

/** Splits the given collations into their character sets (`utf8mb4_bin` under `utf8mb4`). */
function byCharset(collations: string[]): [string, string[]][] {
  const groups = new Map<string, string[]>();
  for (const c of collations) {
    const charset = c.split("_")[0];
    const list = groups.get(charset);
    if (list) list.push(c);
    else groups.set(charset, [c]);
  }
  return [...groups];
}

/**
 * The values of an enum or set: a one-line summary that opens a box with one value per line, so
 * nobody has to write `'a','b'` by hand or read it through a box the size of a length.
 */
function ValuesCell({
  args,
  label,
  disabled,
  onChange,
}: {
  args: string;
  label: string;
  disabled: boolean;
  onChange: (args: string) => void;
}) {
  const t = useT();
  const values = splitValues(args);
  // What is typed, blank lines included, until the box closes; the column gets the parsed list.
  const [draft, setDraft] = useState<string | null>(null);
  const box = useRef<HTMLTextAreaElement>(null);
  const open = draft !== null;
  useEffect(() => {
    if (open) box.current?.focus();
  }, [open]);
  if (open) {
    return (
      <textarea
        ref={box}
        className="my-in mono my-values-box"
        aria-label={t("panels.edit.valuesOf", { name: label })}
        rows={Math.min(8, Math.max(3, draft.split("\n").length))}
        value={draft}
        spellCheck={false}
        onChange={(e) => {
          setDraft(e.target.value);
          onChange(joinValues(e.target.value.split("\n")));
        }}
        onBlur={() => setDraft(null)}
        onKeyDown={(e) => {
          if (e.key === "Escape") setDraft(null);
        }}
      />
    );
  }
  return (
    <button
      type="button"
      className="my-in mono my-values"
      aria-label={t("panels.edit.valuesOf", { name: label })}
      title={values.join("\n")}
      disabled={disabled}
      onClick={() => setDraft(values.join("\n"))}
    >
      {values.length > 0 ? values.join(", ") : t("panels.edit.noValues")}
    </button>
  );
}

function ColumnRow({
  column: c,
  index,
  count,
  initial,
  types,
  update,
}: {
  column: EditColumn;
  index: number;
  count: number;
  initial: Map<number, EditColumn>;
  /** SQLite: the id of the declared-type list; its type is free text and it has no Extra or Comment. */
  types: string | null;
  update: Update;
}) {
  const t = useT();
  const before = initial.get(c.uid);
  const changed =
    before !== undefined &&
    (before.pk !== c.pk ||
      JSON.stringify(before.def) !== JSON.stringify(c.def));
  const state = c.dropped
    ? "dropped"
    : c.origin === null
      ? "new"
      : changed
        ? "changed"
        : "";
  const generated = c.def.generated !== null;
  const off = c.dropped;
  const label = c.def.name;
  const type = splitType(c.def.columnType);
  return (
    <tr
      className={state}
      tabIndex={0}
      onKeyDown={(e) => {
        if (isDeleteKey(e) && (e.target === e.currentTarget || e.ctrlKey)) {
          e.preventDefault();
          update((s) => toggleDropColumn(s, c.uid));
        }
      }}
    >
      <td className="actions">
        <button
          type="button"
          className="btn compact ghost"
          aria-label={t("panels.edit.moveColUp", { name: label })}
          title={t("panels.edit.moveUp")}
          disabled={index === 0}
          onClick={() => update((s) => moveColumn(s, c.uid, -1))}
        >
          ↑
        </button>
        <button
          type="button"
          className="btn compact ghost"
          aria-label={t("panels.edit.moveColDown", { name: label })}
          title={t("panels.edit.moveDown")}
          disabled={index === count - 1}
          onClick={() => update((s) => moveColumn(s, c.uid, 1))}
        >
          ↓
        </button>
      </td>
      <td>
        <input
          type="text"
          className="my-in mono"
          aria-label={t("panels.edit.columnName")}
          value={c.def.name}
          spellCheck={false}
          disabled={off}
          onChange={(e) =>
            update((s) => setColumn(s, c.uid, { name: e.target.value }))
          }
        />
      </td>
      <td>
        {types !== null ? (
          <div className="my-type">
            <input
              type="text"
              className="my-in mono"
              list={types}
              aria-label={t("panels.edit.typeOf", { name: label })}
              value={c.def.columnType}
              spellCheck={false}
              disabled={off || generated}
              onChange={(e) =>
                update((s) =>
                  setColumn(s, c.uid, { columnType: e.target.value }),
                )
              }
            />
            {c.def.generated && (
              <span className="my-badge" title={c.def.generated.expression}>
                {t(
                  c.def.generated.stored
                    ? "sqlitetable.generatedStored"
                    : "sqlitetable.generatedVirtual",
                )}
              </span>
            )}
          </div>
        ) : (
          <div className="my-type">
            <select
              className="my-in mono"
              aria-label={t("panels.edit.typeOf", { name: label })}
              value={type.name}
              disabled={off || generated}
              onChange={(e) => {
                const name = e.target.value;
                // A type that cannot take an option drops it, or the statement would fail.
                update((s) =>
                  setColumn(s, c.uid, {
                    columnType: pickType(name),
                    autoIncrement: c.def.autoIncrement && INTEGER.test(name),
                    onUpdate: TIMESTAMP.test(name) ? c.def.onUpdate : null,
                    srid: SPATIAL.test(name) ? c.def.srid : null,
                  }),
                );
              }}
            >
              {!listsType(type.name) && (
                <option value={type.name}>{type.name}</option>
              )}
              {TYPE_GROUPS.map(([group, types]) => (
                <optgroup key={group} label={t(group)}>
                  {Object.keys(types).map((name) => (
                    <option key={name} value={name}>
                      {name}
                    </option>
                  ))}
                </optgroup>
              ))}
            </select>
            {takesValues(type.name) ? (
              <ValuesCell
                args={type.args}
                label={label}
                disabled={off || generated}
                onChange={(args) =>
                  update((s) =>
                    setColumn(s, c.uid, {
                      columnType: joinType({ ...type, args }),
                    }),
                  )
                }
              />
            ) : (
              showsArgs(type) && (
                <input
                  type="text"
                  className="my-in mono"
                  aria-label={t("panels.edit.typeArgsOf", { name: label })}
                  title={t("panels.edit.typeArgs")}
                  value={type.args}
                  spellCheck={false}
                  disabled={off || generated}
                  onChange={(e) =>
                    update((s) =>
                      setColumn(s, c.uid, {
                        columnType: joinType({ ...type, args: e.target.value }),
                      }),
                    )
                  }
                />
              )
            )}
          </div>
        )}
      </td>
      <td className="center">
        <input
          type="checkbox"
          aria-label={t("panels.edit.notNullOf", { name: label })}
          checked={!c.def.nullable}
          disabled={off || c.pk}
          onChange={(e) =>
            update((s) => setNullable(s, c.uid, !e.target.checked))
          }
        />
      </td>
      <td>
        <DefaultCell column={c} sqlite={types !== null} update={update} />
      </td>
      <td className="center">
        <input
          type="checkbox"
          aria-label={t("panels.edit.inPk", { name: label })}
          title={t("panels.edit.pkTitle")}
          checked={c.pk}
          disabled={off}
          onChange={(e) => update((s) => setPk(s, c.uid, e.target.checked))}
        />
      </td>
      {types === null && (
        <td>
          <div className="my-extra">
            {/* Each option shows only on the types it applies to, or where it is already set. */}
            {(INTEGER.test(type.name) || c.def.autoIncrement) && (
              <label className="my-toggle">
                <input
                  type="checkbox"
                  checked={c.def.autoIncrement}
                  disabled={off || generated}
                  onChange={(e) =>
                    update((s) =>
                      setColumn(s, c.uid, { autoIncrement: e.target.checked }),
                    )
                  }
                />
                auto_increment
              </label>
            )}
            {(TIMESTAMP.test(type.name) || c.def.onUpdate !== null) && (
              <label className="my-toggle" title="ON UPDATE CURRENT_TIMESTAMP">
                <input
                  type="checkbox"
                  checked={c.def.onUpdate !== null}
                  disabled={off || generated}
                  onChange={(e) =>
                    update((s) =>
                      setColumn(s, c.uid, {
                        onUpdate: e.target.checked
                          ? currentTimestampFor(c.def.columnType)
                          : null,
                      }),
                    )
                  }
                />
                {t("panels.edit.onUpdateNow")}
              </label>
            )}
            {c.def.generated && (
              <span
                className="my-badge"
                title={t("panels.edit.generatedAs", {
                  expression: c.def.generated.expression,
                })}
              >
                {c.def.generated.stored ? "STORED" : "VIRTUAL"} GENERATED
              </span>
            )}
            {c.def.invisible && <span className="my-badge">INVISIBLE</span>}
            {(SPATIAL.test(type.name) || c.def.srid !== null) && (
              <label className="my-toggle" title={t("panels.edit.sridTitle")}>
                SRID
                <input
                  type="number"
                  className="my-in mono my-srid"
                  aria-label={t("panels.edit.sridOf", { name: label })}
                  min={0}
                  step={1}
                  value={c.def.srid ?? ""}
                  disabled={off}
                  onChange={(e) => {
                    const n = Number.parseInt(e.target.value, 10);
                    update((s) =>
                      setColumn(s, c.uid, {
                        srid: Number.isNaN(n) || n < 0 ? null : n,
                      }),
                    );
                  }}
                />
              </label>
            )}
          </div>
        </td>
      )}
      {types === null && (
        <td className="my-comment">
          <input
            type="text"
            className="my-in"
            aria-label={t("panels.edit.commentOf", { name: label })}
            value={c.def.comment}
            disabled={off}
            onChange={(e) =>
              update((s) => setColumn(s, c.uid, { comment: e.target.value }))
            }
          />
        </td>
      )}
      <td className="actions">
        <button
          type="button"
          className="btn compact ghost"
          aria-label={t(
            c.dropped
              ? "panels.edit.keepColumn"
              : c.origin === null
                ? "panels.edit.removeColumn"
                : "panels.edit.dropColumn",
            { name: label },
          )}
          title={t(
            c.dropped
              ? "panels.edit.keepColumnTitle"
              : "panels.edit.dropColumnTitle",
          )}
          onClick={() => update((s) => toggleDropColumn(s, c.uid))}
        >
          {c.dropped ? t("panels.edit.undo") : <Icon name="close" />}
        </button>
      </td>
    </tr>
  );
}

/** The Columns table in edit mode. */
export function ColumnsEditor({
  state,
  initial,
  update,
  sqlite = false,
}: {
  state: EditState;
  initial: EditState;
  update: Update;
  /** SQLite's columns: a declared type to type in, no Extra or Comment. */
  sqlite?: boolean;
}) {
  const t = useT();
  const typesId = useId();
  const [where, setWhere] = useState("end");
  const was = new Map(initial.columns.map((c) => [c.uid, c]));
  const live = state.columns.filter((c) => !c.dropped);
  const target =
    where === "first"
      ? "first"
      : live.some((c) => String(c.uid) === where)
        ? Number(where)
        : null;
  return (
    <>
      <table className="my-table my-edit">
        <thead>
          <tr>
            <th />
            <th>{t("panels.table.colName")}</th>
            <th>{t("panels.table.colType")}</th>
            <th>{t("panels.edit.colNotNull")}</th>
            <th>{t("panels.table.colDefault")}</th>
            <th>{t("panels.table.colKey")}</th>
            {!sqlite && <th>{t("panels.table.colExtra")}</th>}
            {!sqlite && <th>{t("panels.table.comment")}</th>}
            <th />
          </tr>
        </thead>
        <tbody>
          {state.columns.map((c, i) => (
            <ColumnRow
              key={c.uid}
              column={c}
              index={i}
              count={state.columns.length}
              initial={was}
              types={sqlite ? typesId : null}
              update={update}
            />
          ))}
        </tbody>
      </table>
      {sqlite && (
        <datalist id={typesId}>
          {SQLITE_TYPES.map((type) => (
            <option key={type} value={type} />
          ))}
        </datalist>
      )}
      <div className="my-addrow">
        <button
          type="button"
          className="btn compact ghost"
          onClick={() =>
            update((s) => addColumn(s, target, sqlite ? "TEXT" : undefined))
          }
        >
          {t("panels.edit.addColumn")}
        </button>
        <select
          className="my-in"
          aria-label={t("panels.edit.whereAria")}
          value={where}
          onChange={(e) => setWhere(e.target.value)}
        >
          <option value="end">{t("panels.edit.atEnd")}</option>
          <option value="first">{t("panels.edit.atStart")}</option>
          {live.map((c) => (
            <option key={c.uid} value={String(c.uid)}>
              {t("panels.edit.after", { name: c.def.name })}
            </option>
          ))}
        </select>
      </div>
    </>
  );
}

const partText = (s: EditState, p: EditIndexPart, unnamed: string) => {
  const base =
    p.col === null
      ? `(${p.expression ?? unnamed})`
      : (s.columns.find((c) => c.uid === p.col)?.def.name ?? "?");
  return `${base}${p.prefix ? `(${p.prefix})` : ""}${p.desc ? " DESC" : ""}`;
};

/** The form for a new index, or for editing one (which drops it and adds the new version). */
function IndexForm({
  state,
  uid,
  initial,
  sqlite,
  onSave,
  onCancel,
}: {
  state: EditState;
  uid: number | null;
  initial: IndexDraft;
  /** SQLite's indexes: INDEX or UNIQUE, whole columns, no comment. */
  sqlite: boolean;
  onSave: (draft: IndexDraft) => void;
  onCancel: () => void;
}) {
  const t = useT();
  const [draft, setDraft] = useState(initial);
  const live = state.columns.filter((c) => !c.dropped);
  const fulltext = draft.kind === "fulltext" || draft.kind === "spatial";
  const setPart = (i: number, patch: Partial<EditIndexPart>) =>
    setDraft((d) => ({
      ...d,
      parts: d.parts.map((p, k) => (k === i ? { ...p, ...patch } : p)),
    }));
  const move = (i: number, by: -1 | 1) =>
    setDraft((d) => {
      const parts = [...d.parts];
      [parts[i], parts[i + by]] = [parts[i + by], parts[i]];
      return { ...d, parts };
    });
  const suggestion = indexNameFor(state, draft.parts);
  const name = draft.name.trim() || suggestion;
  const ready = name !== "" && draft.parts.length > 0;
  return (
    <div className="my-form">
      <div className="my-form-row">
        <label>
          {t("panels.table.colName")}
          <input
            type="text"
            className="my-in mono"
            value={draft.name}
            placeholder={suggestion || "idx_…"}
            spellCheck={false}
            onChange={(e) => setDraft({ ...draft, name: e.target.value })}
          />
        </label>
        <label>
          {t("panels.edit.kind")}
          <select
            className="my-in"
            value={draft.kind}
            onChange={(e) =>
              setDraft({ ...draft, kind: e.target.value as MysqlIndexKind })
            }
          >
            {INDEX_KINDS.filter(([kind]) => !sqlite || kind !== "fulltext").map(
              ([kind, text]) => (
                <option key={kind} value={kind}>
                  {text}
                </option>
              ),
            )}
            {draft.kind === "spatial" && (
              <option value="spatial">SPATIAL</option>
            )}
          </select>
        </label>
        {!sqlite && (
          <label>
            {t("panels.table.comment")}
            <input
              type="text"
              className="my-in"
              value={draft.comment}
              onChange={(e) => setDraft({ ...draft, comment: e.target.value })}
            />
          </label>
        )}
      </div>
      <table className="my-table my-edit">
        <thead>
          <tr>
            <th />
            <th>{t("panels.edit.column")}</th>
            {!sqlite && <th>{t("panels.edit.prefixLength")}</th>}
            <th>DESC</th>
            <th />
          </tr>
        </thead>
        <tbody>
          {draft.parts.map((p, i) => (
            // The order of the parts is the order of the index; they have no id of their own.
            // biome-ignore lint/suspicious/noArrayIndexKey: see above.
            <tr key={i}>
              <td className="actions">
                <button
                  type="button"
                  className="btn compact ghost"
                  aria-label={t("panels.edit.moveIndexColUp")}
                  disabled={i === 0}
                  onClick={() => move(i, -1)}
                >
                  ↑
                </button>
                <button
                  type="button"
                  className="btn compact ghost"
                  aria-label={t("panels.edit.moveIndexColDown")}
                  disabled={i === draft.parts.length - 1}
                  onClick={() => move(i, 1)}
                >
                  ↓
                </button>
              </td>
              <td>
                <select
                  className="my-in mono"
                  aria-label={t("panels.edit.indexColumn")}
                  value={p.col ?? ""}
                  onChange={(e) => setPart(i, { col: Number(e.target.value) })}
                >
                  {live.map((c) => (
                    <option key={c.uid} value={c.uid}>
                      {c.def.name}
                    </option>
                  ))}
                </select>
              </td>
              {!sqlite && (
                <td>
                  <input
                    type="number"
                    min={1}
                    className="my-in"
                    aria-label={t("panels.edit.prefixLength")}
                    placeholder={t("panels.edit.wholeColumn")}
                    value={p.prefix ?? ""}
                    disabled={fulltext}
                    onChange={(e) =>
                      setPart(i, {
                        prefix:
                          e.target.value === "" ? null : Number(e.target.value),
                      })
                    }
                  />
                </td>
              )}
              <td className="center">
                <input
                  type="checkbox"
                  aria-label={t("panels.edit.descending")}
                  checked={p.desc}
                  disabled={fulltext}
                  onChange={(e) => setPart(i, { desc: e.target.checked })}
                />
              </td>
              <td className="actions">
                <button
                  type="button"
                  className="btn compact ghost"
                  aria-label={t("panels.edit.removeFromIndex")}
                  onClick={() =>
                    setDraft({
                      ...draft,
                      parts: draft.parts.filter((_, k) => k !== i),
                    })
                  }
                >
                  <Icon name="close" />
                </button>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      <div className="my-addrow">
        <button
          type="button"
          className="btn compact ghost"
          disabled={live.length === 0}
          onClick={() => {
            const unused = live.find(
              (c) => !draft.parts.some((p) => p.col === c.uid),
            );
            const pick = unused ?? live[0];
            setDraft({
              ...draft,
              parts: [
                ...draft.parts,
                { col: pick.uid, expression: null, prefix: null, desc: false },
              ],
            });
          }}
        >
          {t("panels.edit.addIndexColumn")}
        </button>
        <span className="spacer" />
        <button type="button" className="btn compact ghost" onClick={onCancel}>
          {t("common.cancel")}
        </button>
        <button
          type="button"
          className="btn compact primary"
          disabled={!ready}
          onClick={() => onSave({ ...draft, name })}
        >
          {uid === null
            ? t("panels.edit.addIndex")
            : t("panels.edit.saveIndex")}
        </button>
      </div>
    </div>
  );
}

/** The Indexes table in edit mode. */
export function IndexesEditor({
  state,
  initial,
  update,
  sqlite = false,
}: {
  state: EditState;
  initial: EditState;
  update: Update;
  /** SQLite's indexes: the comment column shows a partial index's WHERE, and such an index is only kept or dropped. */
  sqlite?: boolean;
}) {
  const t = useT();
  // uid null: a new index.
  const [form, setForm] = useState<{
    uid: number | null;
    draft: IndexDraft;
  } | null>(null);
  const was = new Map(initial.indexes.map((i) => [i.uid, i]));
  const edit = (i: EditIndex) =>
    setForm({
      uid: i.uid,
      draft: { name: i.name, kind: i.kind, parts: i.parts, comment: i.comment },
    });
  return (
    <>
      <table className="my-table my-edit">
        <thead>
          <tr>
            <th>{t("panels.table.colName")}</th>
            <th>{t("panels.edit.kind")}</th>
            <th>{t("panels.table.colColumns")}</th>
            <th>{sqlite ? "WHERE" : t("panels.table.comment")}</th>
            <th />
          </tr>
        </thead>
        <tbody>
          {state.indexes.map((i) => {
            const stale = droppedUses(state, i);
            const expression = i.parts.some((p) => p.col === null);
            const partial = sqlite && i.comment !== "";
            const before = was.get(i.uid);
            const changed =
              before !== undefined &&
              JSON.stringify(before) !== JSON.stringify(i);
            return (
              <tr
                key={i.uid}
                className={
                  i.dropped
                    ? "dropped"
                    : i.origin === null
                      ? "new"
                      : changed
                        ? "changed"
                        : ""
                }
              >
                <td className="mono">{i.name}</td>
                <td>{i.kind.toUpperCase()}</td>
                <td className="mono">
                  {i.parts
                    .map((p) => partText(state, p, t("panels.edit.expression")))
                    .join(", ")}
                  {stale.length > 0 && !i.dropped && (
                    <span className="my-note warn">
                      {" "}
                      {t(
                        stale.length === 1
                          ? "panels.edit.usesDroppedOne"
                          : "panels.edit.usesDroppedMany",
                        { columns: stale.join(", ") },
                      )}
                    </span>
                  )}
                </td>
                <td className={sqlite ? "mono" : undefined}>{i.comment}</td>
                <td className="actions">
                  <button
                    type="button"
                    className="btn compact ghost"
                    disabled={i.dropped || expression || partial}
                    title={t(
                      expression
                        ? "panels.edit.exprIndexTitle"
                        : partial
                          ? "sqlitetable.partialIndexTitle"
                          : "panels.edit.editIndexTitle",
                    )}
                    onClick={() => edit(i)}
                  >
                    {t("panels.table.edit")}
                  </button>
                  <button
                    type="button"
                    className="btn compact ghost"
                    aria-label={t(
                      i.dropped
                        ? "panels.edit.keepIndex"
                        : "panels.edit.dropIndex",
                      { name: i.name },
                    )}
                    title={t(
                      i.dropped
                        ? "panels.edit.keepIndexTitle"
                        : "panels.edit.dropIndexTitle",
                    )}
                    onClick={() => update((s) => toggleDropIndex(s, i.uid))}
                  >
                    {i.dropped ? t("panels.edit.undo") : <Icon name="close" />}
                  </button>
                </td>
              </tr>
            );
          })}
          {state.indexes.length === 0 && (
            <tr>
              <td className="empty" colSpan={5}>
                {t("panels.table.noIndexes")}
              </td>
            </tr>
          )}
        </tbody>
      </table>
      {form ? (
        <IndexForm
          state={state}
          uid={form.uid}
          initial={form.draft}
          sqlite={sqlite}
          onCancel={() => setForm(null)}
          onSave={(draft) => {
            update((s) => saveIndex(s, form.uid, draft));
            setForm(null);
          }}
        />
      ) : (
        <div className="my-addrow">
          <button
            type="button"
            className="btn compact ghost"
            onClick={() =>
              setForm({
                uid: null,
                draft: { name: "", kind: "index", parts: [], comment: "" },
              })
            }
          >
            {t("panels.edit.addIndexButton")}
          </button>
        </div>
      )}
    </>
  );
}

/** Engine, collation, comment and auto increment of the Summary, as inputs. */
export function OptionsEditor({
  options,
  loaded,
  collations,
  update,
}: {
  options: MysqlTableOptions;
  loaded: MysqlTableOptions;
  collations: string[];
  update: Update;
}) {
  const t = useT();
  const id = useId();
  const collationChanged = options.collation !== loaded.collation;
  const set = (patch: Partial<MysqlTableOptions>) =>
    update((s) => setOptions(s, patch));
  return (
    <>
      <dt>{t("panels.table.engine")}</dt>
      <dd>
        <select
          className="my-in"
          aria-label={t("panels.table.engine")}
          value={options.engine ?? ""}
          onChange={(e) => set({ engine: e.target.value || null })}
        >
          <option value="">{t("menus.serverDefault")}</option>
          {(options.engine && !ENGINES.includes(options.engine)
            ? [options.engine, ...ENGINES]
            : ENGINES
          ).map((e) => (
            <option key={e} value={e}>
              {e}
            </option>
          ))}
        </select>
      </dd>
      <dt>{t("panels.table.collation")}</dt>
      <dd>
        <select
          className="my-in"
          aria-label={t("panels.table.collation")}
          value={options.collation ?? ""}
          onChange={(e) => set({ collation: e.target.value || null })}
        >
          <option value="">{t("menus.serverDefault")}</option>
          {options.collation && !collations.includes(options.collation) && (
            <option value={options.collation}>{options.collation}</option>
          )}
          {byCharset(collations).map(([charset, list]) => (
            <optgroup key={charset} label={charset}>
              {list.map((c) => (
                <option key={c} value={c}>
                  {c}
                </option>
              ))}
            </optgroup>
          ))}
        </select>
        {collationChanged && (
          <div className="my-choice">
            <label className="my-toggle">
              <input
                type="radio"
                name={`${id}-convert`}
                checked={!options.convert}
                onChange={() => set({ convert: false })}
              />
              {t("panels.edit.convertNo")}
            </label>
            <label className="my-toggle">
              <input
                type="radio"
                name={`${id}-convert`}
                checked={options.convert}
                onChange={() => set({ convert: true })}
              />
              {t("panels.edit.convertYes")}
            </label>
            {options.convert && (
              <p className="my-note warn">{t("panels.edit.convertWarn")}</p>
            )}
          </div>
        )}
      </dd>
      <dt>{t("panels.table.comment")}</dt>
      <dd>
        <input
          type="text"
          className="my-in"
          aria-label={t("panels.edit.tableComment")}
          value={options.comment}
          onChange={(e) => set({ comment: e.target.value })}
        />
      </dd>
      <dt>{t("panels.table.autoIncrement")}</dt>
      <dd>
        <input
          type="number"
          min={1}
          className="my-in"
          aria-label={t("panels.edit.nextAutoIncrement")}
          value={options.autoIncrement ?? ""}
          onChange={(e) =>
            set({
              autoIncrement:
                e.target.value === "" ? null : Number(e.target.value),
            })
          }
        />
      </dd>
    </>
  );
}
