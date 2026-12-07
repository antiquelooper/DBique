import {
  type CSSProperties,
  type KeyboardEvent,
  useRef,
  useState,
} from "react";
import { api } from "../../../lib/api";
import { type TextKey, t, useT } from "../../../lib/i18n";
import type {
  AppError,
  Connection,
  KeyEdit,
  KeyItem,
} from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { Icon, IconButton } from "../../Icon";
import { ConfirmDialog, ErrorBox, Modal } from "../../Modal";

/** Form state for one row, or a new key's first value. */
export interface Draft {
  field: string;
  value: string;
  score: string;
  /** Lists: push to the head instead of the tail. */
  head: boolean;
  /** Streams: entry id; blank lets Redis assign one. */
  id: string;
}

const NEW_TYPES: [type: string, label: string][] = [
  ["string", "String"],
  ["hash", "Hash"],
  ["list", "List"],
  ["set", "Set"],
  ["zset", "ZSet"],
  ["stream", "Stream"],
  ["ReJSON-RL", "JSON"],
];

const VALUE_LABEL: Record<string, TextKey> = {
  set: "rkey.member",
  zset: "rkey.member",
  stream: "rkey.fields",
  "ReJSON-RL": "rkey.json",
};

const JSON_SPACE = " \t\n\r";

/**
 * Re-indents JSON text without parsing its values, so big numbers keep every digit
 * (JSON.parse would round them). Null when the text is not JSON.
 */
export function prettyJson(text: string): string | null {
  try {
    JSON.parse(text);
  } catch {
    return null;
  }
  let out = "";
  let depth = 0;
  const newline = () => `\n${"  ".repeat(depth)}`;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === '"') {
      // Copy the whole string literal, escapes included.
      let end = i + 1;
      while (text[end] !== '"') end += text[end] === "\\" ? 2 : 1;
      out += text.slice(i, end + 1);
      i = end;
    } else if (c === "{" || c === "[") {
      let next = i + 1;
      while (JSON_SPACE.includes(text[next])) next++;
      if (text[next] === "}" || text[next] === "]") {
        out += c + text[next];
        i = next;
      } else {
        depth++;
        out += c + newline();
      }
    } else if (c === "}" || c === "]") {
      depth--;
      out += newline() + c;
    } else if (c === ",") out += c + newline();
    else if (c === ":") out += ": ";
    else if (!JSON_SPACE.includes(c)) out += c;
  }
  return out;
}

/** `{"field": "value", …}` as XADD pairs; non-string values keep their JSON text. */
function streamFields(text: string): [string, string][] {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    parsed = null;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    throw new Error(t("rkey.fieldsJson"));
  }
  return Object.entries(parsed).map(([k, v]) => [
    k,
    typeof v === "string" ? v : JSON.stringify(v),
  ]);
}

/** The edit that saves `draft`: adds an element, or replaces `row` when editing one. */
export function toEdit(
  type: string,
  draft: Draft,
  row: KeyItem | null,
): KeyEdit {
  switch (type) {
    case "hash":
      return {
        op: "hashSet",
        field: draft.field,
        value: draft.value,
        oldField: row?.key ?? null,
      };
    case "list":
      return row
        ? {
            op: "listSet",
            index: Number(row.key),
            old: row.value,
            value: draft.value,
          }
        : { op: "listPush", value: draft.value, head: draft.head };
    case "set":
      return {
        op: "setAdd",
        member: draft.value,
        oldMember: row?.value ?? null,
      };
    case "zset":
      return {
        op: "zsetAdd",
        member: draft.value,
        score: draft.score.trim(),
        oldMember: row?.value ?? null,
      };
    case "stream":
      return {
        op: "streamAdd",
        id: draft.id.trim() || null,
        fields: streamFields(draft.value),
      };
    case "ReJSON-RL":
      return { op: "jsonSet", value: draft.value };
    default:
      return { op: "stringSet", value: draft.value };
  }
}

function ValueFields({
  type,
  draft,
  set,
  position,
}: {
  type: string;
  draft: Draft;
  set: (patch: Partial<Draft>) => void;
  /** Lists: ask where to push. */
  position: boolean;
}) {
  const tr = useT();
  const large = type === "string" || type === "ReJSON-RL" || type === "stream";
  return (
    <>
      {type === "hash" && (
        <label className="field">
          <span>{tr("rkey.field")}</span>
          <input
            type="text"
            required
            spellCheck={false}
            value={draft.field}
            onChange={(e) => set({ field: e.target.value })}
          />
        </label>
      )}
      {type === "stream" && (
        <label className="field">
          <span>ID</span>
          <input
            type="text"
            spellCheck={false}
            placeholder={tr("rkey.idPlaceholder")}
            value={draft.id}
            onChange={(e) => set({ id: e.target.value })}
          />
        </label>
      )}
      <label className="field top">
        <span>{tr(VALUE_LABEL[type] ?? "results.value")}</span>
        <textarea
          className="value-input"
          rows={large ? 10 : 4}
          spellCheck={false}
          placeholder={type === "stream" ? '{"field": "value"}' : undefined}
          value={draft.value}
          onChange={(e) => set({ value: e.target.value })}
        />
      </label>
      {type === "zset" && (
        <label className="field">
          <span>{tr("rkey.score")}</span>
          <input
            type="text"
            inputMode="decimal"
            required
            value={draft.score}
            onChange={(e) => set({ score: e.target.value })}
          />
        </label>
      )}
      {type === "list" && position && (
        <label className="field">
          <span>{tr("rkey.position")}</span>
          <select
            value={draft.head ? "head" : "tail"}
            onChange={(e) => set({ head: e.target.value === "head" })}
          >
            <option value="tail">{tr("rkey.tail")}</option>
            <option value="head">{tr("rkey.head")}</option>
          </select>
        </label>
      )}
    </>
  );
}

/** Adds a row, or edits `row`. */
export function RowDialog({
  type,
  row,
  onClose,
  onSave,
}: {
  type: string;
  row: KeyItem | null;
  onClose: () => void;
  /** False when the save was declined: the dialog stays open. */
  onSave: (edit: KeyEdit) => Promise<boolean>;
}) {
  const tr = useT();
  const [draft, setDraft] = useState<Draft>({
    field: row?.key ?? "",
    value: row?.value ?? "",
    score: row?.score ?? "",
    head: false,
    id: "",
  });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<AppError | null>(null);

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      if (await onSave(toEdit(type, draft, row))) onClose();
      else setBusy(false);
    } catch (e) {
      setError(toAppError(e));
      setBusy(false);
    }
  };

  return (
    <Modal
      title={row ? tr("rkey.editRow") : tr("rkey.addRow")}
      className="wide"
      onClose={onClose}
      onSubmit={save}
      actions={
        <>
          <button type="button" className="btn" onClick={onClose}>
            {tr("common.cancel")}
          </button>
          <button type="submit" className="btn primary" disabled={busy}>
            {busy ? tr("rkey.saving") : tr("rkey.save")}
          </button>
        </>
      }
    >
      <ValueFields
        type={type}
        draft={draft}
        set={(patch) => setDraft((d) => ({ ...d, ...patch }))}
        position={!row}
      />
      {error && <ErrorBox error={error} />}
    </Modal>
  );
}

/** One row of a new key's collection: a Hash field and value, a List value, a Set member, a ZSet member and score, or a Stream field and value. */
interface NewRow {
  id: number;
  a: string;
  b: string;
}

interface RowLayout {
  /** Column labels; `b` is absent for the types with one value per row. */
  a: TextKey;
  b?: TextKey;
  /** The column whose text may span lines (Shift+Enter). */
  multiline?: "a" | "b";
  reorder?: boolean;
}

const ROW_LAYOUT: Record<string, RowLayout> = {
  hash: { a: "rkey.field", b: "results.value", multiline: "b" },
  list: { a: "results.value", multiline: "a", reorder: true },
  set: { a: "rkey.member" },
  zset: { a: "rkey.member", b: "rkey.score" },
  stream: { a: "rkey.field", b: "results.value", multiline: "b" },
};

/** What Redis takes for a score: a number, or inf / -inf. */
const SCORE = /^[+-]?(inf(inity)?|(\d+\.?\d*|\.\d+)(e[+-]?\d+)?)$/i;

const isFilled = (r: NewRow) => r.a !== "" || r.b !== "";

/** One blank row after the last filled one (the blank row already there is kept, so its focus stays), so there is always a row to type into. */
function withSpare(rows: NewRow[], blank: () => NewRow): NewRow[] {
  let end = rows.length;
  while (end > 0 && !isFilled(rows[end - 1])) end--;
  return [...rows.slice(0, end), rows[end] ?? blank()];
}

interface RowIssues {
  /** Per row, a message for the cell that has a problem. */
  cells: { a?: string; b?: string }[];
  /** A problem that stops the key from being created; duplicates only warn (the later row wins). */
  blocked: boolean;
  filled: number;
}

function checkRows(type: string, rows: NewRow[]): RowIssues {
  const names = new Map<string, number>();
  if (type === "hash" || type === "set" || type === "zset") {
    for (const r of rows) {
      if (r.a !== "") names.set(r.a, (names.get(r.a) ?? 0) + 1);
    }
  }
  let blocked = false;
  const cells = rows.map((r) => {
    if (!isFilled(r)) return {};
    if (r.a === "") {
      blocked = true;
      return { a: t("rkey.required", { field: t(ROW_LAYOUT[type].a) }) };
    }
    if (type === "zset" && !SCORE.test(r.b)) {
      blocked = true;
      return { b: t("rkey.badScore") };
    }
    return (names.get(r.a) ?? 0) > 1 ? { a: t("rkey.duplicate") } : {};
  });
  return { cells, blocked, filled: rows.filter(isFilled).length };
}

/** The edits that create the key: one per filled row (the backend writes them with one command), or one entry for a stream. */
function rowEdits(type: string, rows: NewRow[], id: string): KeyEdit[] {
  const filled = rows.filter(isFilled);
  switch (type) {
    case "hash":
      return filled.map(
        (r): KeyEdit => ({
          op: "hashSet",
          field: r.a,
          value: r.b,
          oldField: null,
        }),
      );
    case "list":
      return filled.map(
        (r): KeyEdit => ({ op: "listPush", value: r.a, head: false }),
      );
    case "set":
      return filled.map(
        (r): KeyEdit => ({ op: "setAdd", member: r.a, oldMember: null }),
      );
    case "zset":
      return filled.map(
        (r): KeyEdit => ({
          op: "zsetAdd",
          member: r.a,
          score: r.b,
          oldMember: null,
        }),
      );
    default:
      return [
        {
          op: "streamAdd",
          id: id.trim() || null,
          fields: filled.map((r): [string, string] => [r.a, r.b]),
        },
      ];
  }
}

/** Rows for a new key's items. Enter moves to the next cell (and row), Shift+Enter breaks a line in a value. */
function RowsEditor({
  type,
  rows,
  issues,
  onChange,
}: {
  type: string;
  rows: NewRow[];
  issues: RowIssues["cells"];
  onChange: (rows: NewRow[]) => void;
}) {
  const tr = useT();
  const layout = ROW_LAYOUT[type];
  const root = useRef<HTMLDivElement>(null);
  const cols = layout.b ? 2 : 1;
  const focus = (row: number, col: number) =>
    root.current
      ?.querySelector<HTMLElement>(`[data-cell="${row}:${col}"]`)
      ?.focus();
  const onKey = (e: KeyboardEvent<HTMLElement>, row: number, col: number) => {
    // The Enter that confirms an IME candidate (Korean, Japanese) is not a command.
    if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing) return;
    e.preventDefault();
    if (col + 1 < cols) focus(row, col + 1);
    else focus(row + 1, 0);
  };
  const swap = (i: number, j: number) => {
    const next = [...rows];
    [next[i], next[j]] = [next[j], next[i]];
    onChange(next);
  };
  const cell = (row: NewRow, i: number, col: "a" | "b") => {
    const label = tr(col === "a" ? layout.a : (layout.b ?? layout.a));
    const props = {
      "data-cell": `${i}:${col === "a" ? 0 : 1}`,
      "aria-label": `${label} ${i + 1}`,
      spellCheck: false,
      value: row[col],
      className: issues[i]?.[col] ? "rows-cell bad" : "rows-cell",
      title: issues[i]?.[col],
      onChange: (e: { target: { value: string } }) =>
        onChange(
          rows.map((r, k) => (k === i ? { ...r, [col]: e.target.value } : r)),
        ),
      onKeyDown: (e: KeyboardEvent<HTMLElement>) =>
        onKey(e, i, col === "a" ? 0 : 1),
    };
    return layout.multiline === col ? (
      <textarea
        rows={1}
        {...props}
        className={`${props.className} rows-text`}
      />
    ) : (
      <input type="text" {...props} />
    );
  };
  return (
    <div
      className="rows-editor"
      ref={root}
      style={{ "--cols": cols } as CSSProperties}
    >
      <div className="rows-row rows-head">
        <span>{tr(layout.a)}</span>
        {layout.b && <span>{tr(layout.b)}</span>}
        <span />
      </div>
      {rows.map((row, i) => (
        <div className="rows-row" key={row.id}>
          {cell(row, i, "a")}
          {layout.b && cell(row, i, "b")}
          <span className="rows-actions">
            {layout.reorder && (
              <>
                <IconButton
                  icon="up"
                  label={tr("rkey.moveUp", { n: i + 1 })}
                  disabled={i === 0}
                  onClick={() => swap(i, i - 1)}
                />
                <IconButton
                  icon="down"
                  label={tr("rkey.moveDown", { n: i + 1 })}
                  disabled={i === rows.length - 1 || !isFilled(rows[i + 1])}
                  onClick={() => swap(i, i + 1)}
                />
              </>
            )}
            <IconButton
              icon="close"
              label={tr("rkey.removeRow", { n: i + 1 })}
              disabled={!isFilled(row)}
              onClick={() => onChange(rows.filter((_, k) => k !== i))}
            />
          </span>
        </div>
      ))}
    </div>
  );
}

export function NewKeyDialog({
  conn,
  db,
  onClose,
  onCreated,
}: {
  conn: Connection;
  db: string;
  onClose: () => void;
  onCreated: (key: string, type: string) => void;
}) {
  const tr = useT();
  const [type, setType] = useState("string");
  const [key, setKey] = useState("");
  const [ttl, setTtl] = useState("");
  const [draft, setDraft] = useState<Draft>({
    field: "",
    value: "",
    score: "",
    head: false,
    id: "",
  });
  const nextRow = useRef(0);
  const blank = (): NewRow => ({ id: nextRow.current++, a: "", b: "" });
  const [rows, setRows] = useState<NewRow[]>(() => [blank()]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<AppError | null>(null);
  // App shows one dialog at a time, so host.confirm would replace this form: ask here.
  const [asking, setAsking] = useState(false);

  const layout = ROW_LAYOUT[type];
  const issues = layout ? checkRows(type, rows) : null;
  const ready =
    key !== "" && (!issues || (issues.filled > 0 && !issues.blocked));

  const create = async () => {
    setBusy(true);
    setError(null);
    try {
      const seconds = ttl.trim() ? Number(ttl) : null;
      await api.redisKeyCreate(
        conn.id,
        db,
        key,
        layout ? rowEdits(type, rows, draft.id) : [toEdit(type, draft, null)],
        seconds === null ? null : seconds * 1000,
      );
      onCreated(key, type);
    } catch (e) {
      setError(toAppError(e));
      setBusy(false);
    }
  };
  const save = () => {
    if (!ready) return;
    if (conn.production) setAsking(true);
    else create();
  };

  return (
    <>
      <Modal
        title={tr("rkey.newKey", { db })}
        className="wide"
        onClose={onClose}
        onSubmit={save}
        actions={
          <>
            <button type="button" className="btn" onClick={onClose}>
              {tr("common.cancel")}
            </button>
            <button
              type="submit"
              className="btn primary"
              disabled={busy || !ready}
            >
              {busy ? tr("rkey.creating") : tr("menus.create")}
            </button>
          </>
        }
      >
        <label className="field">
          <span>{tr("rkey.type")}</span>
          <select
            value={type}
            onChange={(e) => {
              setType(e.target.value);
              setRows([blank()]);
            }}
          >
            {NEW_TYPES.map(([value, label]) => (
              <option key={value} value={value}>
                {label}
              </option>
            ))}
          </select>
        </label>
        <label className="field">
          <span>{tr("rkey.key")}</span>
          <input
            type="text"
            required
            spellCheck={false}
            value={key}
            onChange={(e) => setKey(e.target.value)}
          />
        </label>
        <label className="field">
          <span>{tr("rdmenu.ttlSeconds")}</span>
          <input
            type="number"
            min={1}
            step={1}
            placeholder={tr("rkey.noExpiry")}
            value={ttl}
            onChange={(e) => setTtl(e.target.value)}
          />
        </label>
        {type === "stream" && (
          <label className="field">
            <span>ID</span>
            <input
              type="text"
              spellCheck={false}
              placeholder={tr("rkey.idPlaceholder")}
              value={draft.id}
              onChange={(e) => setDraft((d) => ({ ...d, id: e.target.value }))}
            />
          </label>
        )}
        {layout && issues ? (
          <RowsEditor
            type={type}
            rows={rows}
            issues={issues.cells}
            onChange={(next) => setRows(withSpare(next, blank))}
          />
        ) : (
          <ValueFields
            type={type}
            draft={draft}
            set={(patch) => setDraft((d) => ({ ...d, ...patch }))}
            position={false}
          />
        )}
        {error && <ErrorBox error={error} />}
      </Modal>
      {asking && (
        <ConfirmDialog
          title={tr("conn.write.title", { name: conn.name })}
          message={tr("conn.write.actionMessage", {
            name: conn.name,
            what: tr("conn.write.createKey", { key }),
          })}
          confirmLabel={tr("conn.write.apply")}
          onConfirm={create}
          onClose={() => setAsking(false)}
        />
      )}
    </>
  );
}

/** A whole value, indented when it is JSON. */
export function ValueDialog({
  title,
  value,
  onClose,
}: {
  title: string;
  value: string;
  onClose: () => void;
}) {
  const tr = useT();
  return (
    <Modal
      title={title}
      className="wide"
      onClose={onClose}
      onSubmit={onClose}
      actions={
        <>
          <button
            type="button"
            className="btn"
            onClick={() => navigator.clipboard.writeText(value)}
          >
            <Icon name="copy" />
            {tr("common.copy")}
          </button>
          <button type="submit" className="btn primary">
            {tr("common.close")}
          </button>
        </>
      }
    >
      <pre className="value-view">{prettyJson(value) ?? value}</pre>
    </Modal>
  );
}
