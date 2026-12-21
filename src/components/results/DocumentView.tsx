import {
  type KeyboardEvent,
  type MouseEvent,
  memo,
  type ReactNode,
  useCallback,
  useDeferredValue,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  type Editing,
  NO_CHANGES,
  REVERT,
  setCell,
  toggleDeleted,
} from "../../lib/editing";
import type { PanelFont } from "../../lib/fonts";
import type { Host } from "../../lib/host";
import { locale, type TextKey, useT } from "../../lib/i18n";
import { isDeleteKey, pressed, tip, useKeymap } from "../../lib/keymap";
import type { Connection, QueryResult } from "../../lib/types";
import { ContextMenu, type MenuEntry } from "../ContextMenu";
import {
  addressable,
  effective,
  getPath,
  plainText,
  sameJson,
} from "../editing/mongo";
import { Icon, IconButton } from "../Icon";
import { joinGroups } from "../menus";
import {
  docEditEntries,
  documentEditEntries,
  documentEntries,
  fieldEntries,
  gridEntries,
} from "../menus/mongoDocMenu";
import { relaxed } from "../menus/mongoQuery";
import { docFindText, docJsonText } from "./docText";
import { gridEdit, gridEditEntries } from "./EditBar";
import { ResultGrid } from "./ResultGrid";
import { ExportButton, FindBar, stepIndex } from "./ResultTools";
import { PAGE_SIZES } from "./RunResults";

type View = "list" | "json" | "table";

const VIEWS: [View, TextKey][] = [
  ["list", "doc.viewList"],
  ["json", "doc.viewJson"],
  ["table", "doc.viewTable"],
];

/**
 * The page the server fetched of a find or aggregate: the view holds that page only,
 * and moving or resizing asks the server for another one.
 */
export interface DocPaging {
  /** 0-based. */
  page: number;
  pageSize: number;
  /** Documents exist after this page. */
  hasMore: boolean;
  /** All documents, once known. */
  total?: number;
  /** `estimate` shows as `~N`, `atLeast` as `N+`. */
  totalKind?: "estimate" | "atLeast";
  /** A page is loading: the controls wait. */
  busy: boolean;
  onPage: (page: number) => void;
  onSize: (size: number) => void;
}

/** A BSON value printed the way mongosh and Compass print it; `cls` picks the color. */
interface Shown {
  cls: "num" | "str" | "kw" | "id";
  text: string;
  hint?: string;
}

/** Scalars and canonical Extended JSON wrappers; null means a plain object or array to expand. */
function bson(v: unknown): Shown | null {
  if (typeof v === "string") return { cls: "str", text: JSON.stringify(v) };
  if (typeof v === "number") return { cls: "num", text: String(v) };
  if (v === null || typeof v !== "object")
    return { cls: "kw", text: String(v) };
  if (Array.isArray(v)) return null;
  const entries = Object.entries(v);
  if (entries.length !== 1) return null;
  const [[k, x]] = entries;
  if (typeof x === "string") {
    switch (k) {
      case "$oid":
        return { cls: "id", text: `ObjectId('${x}')` };
      case "$numberInt":
        return { cls: "num", text: x };
      case "$numberDouble":
        return { cls: "num", text: String(Number(x)) };
      case "$numberLong":
        return { cls: "num", text: `Long('${x}')` };
      case "$numberDecimal":
        return { cls: "num", text: `Decimal128('${x}')` };
      case "$code":
        return { cls: "str", text: `Code(${JSON.stringify(x)})` };
      case "$symbol":
        return { cls: "str", text: `Symbol(${JSON.stringify(x)})` };
    }
    return null;
  }
  if (k === "$minKey") return { cls: "kw", text: "MinKey()" };
  if (k === "$maxKey") return { cls: "kw", text: "MaxKey()" };
  if (k === "$undefined") return { cls: "kw", text: "undefined" };
  // A user field can start with "$" too; only object payloads can be the BSON types below.
  if (x === null || typeof x !== "object") return null;
  // The backend's canonical EJSON fixes these payload shapes; a stray user field just prints "undefined".
  const p = x as Record<string, unknown>;
  switch (k) {
    case "$date": {
      const ms = Number(p.$numberLong);
      const d = new Date(ms);
      // BSON dates span all of Int64; JS dates do not.
      if (Number.isNaN(d.getTime())) return { cls: "num", text: `Date(${ms})` };
      return {
        cls: "num",
        text: `ISODate('${d.toISOString().replace("Z", "+00:00")}')`,
        hint: d.toLocaleString(locale(), { timeZoneName: "short" }),
      };
    }
    case "$binary": {
      const base64 = String(p.base64);
      if (p.subType === "04") {
        const hex = Array.from(atob(base64), (c) =>
          c.charCodeAt(0).toString(16).padStart(2, "0"),
        ).join("");
        const uuid = hex.replace(/^(.{8})(.{4})(.{4})(.{4})/, "$1-$2-$3-$4-");
        if (hex.length === 32) return { cls: "id", text: `UUID('${uuid}')` };
      }
      const subType = Number.parseInt(String(p.subType), 16);
      return {
        cls: "id",
        text: `Binary.createFromBase64('${base64}', ${subType})`,
      };
    }
    case "$timestamp":
      return { cls: "num", text: `Timestamp({ t: ${p.t}, i: ${p.i} })` };
    case "$regularExpression":
      return { cls: "str", text: `/${p.pattern}/${p.options}` };
  }
  return null;
}

/** The cards of an editable result are the options of one list, so they can be selected. */
const LISTBOX = {
  role: "listbox",
  "aria-multiselectable": true,
} as const;

/** What the cards ask the view to do on right-click: the view owns the one open menu. */
interface Menus {
  field: (e: MouseEvent, row: number, path: string, value: unknown) => void;
  doc: (e: MouseEvent, row: number) => void;
}

/** What the fields of one card need besides their own value. */
interface CardEnv {
  menus: Menus;
  row: number;
  /** The stored document, to tell which fields changed; read only when `compare`. */
  stored: unknown;
  compare: boolean;
  /** Commits text typed into a field; undefined when the card cannot be edited. */
  commit?: (path: string, text: string) => void;
}

/** Inline editor of a scalar value: Enter and leaving the field commit, Escape cancels. */
function ValueInput({
  initial,
  onDone,
}: {
  initial: string;
  /** The typed text (null when cancelled), and whether a key ended it rather than focus moving away. */
  onDone: (text: string | null, byKey: boolean) => void;
}) {
  const t = useT();
  const input = useRef<HTMLInputElement>(null);
  // Enter unmounts the input, which may blur it as well; only the first ending counts.
  const done = useRef(false);
  const finish = (text: string | null, byKey: boolean) => {
    if (done.current) return;
    done.current = true;
    onDone(text, byKey);
  };
  useEffect(() => {
    input.current?.focus();
    input.current?.select();
  }, []);
  return (
    <input
      ref={input}
      type="text"
      className="doc-input"
      aria-label={t("results.value")}
      spellCheck={false}
      defaultValue={initial}
      size={Math.max(12, initial.length + 2)}
      onKeyDown={(e) => {
        // Enter that ends an IME composition (Korean, Japanese) is not a commit.
        if (e.nativeEvent.isComposing) return;
        if (e.key === "Enter") finish(e.currentTarget.value, true);
        else if (e.key === "Escape") finish(null, true);
        else return;
        e.preventDefault();
        e.stopPropagation();
      }}
      onBlur={(e) => finish(e.currentTarget.value, false)}
    />
  );
}

function Field({
  name,
  path,
  value,
  env,
  editable,
}: {
  name: string;
  /** Dotted path from the document root; array elements are their index. */
  path: string;
  value: unknown;
  env: CardEnv;
  /** The path can be addressed and is not under `_id`. */
  editable: boolean;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [typing, setTyping] = useState(false);
  // A key that ends the editing leaves the focus on the value, not on the page.
  const button = useRef<HTMLButtonElement>(null);
  const refocus = useRef(false);
  useEffect(() => {
    if (!typing && refocus.current) {
      refocus.current = false;
      button.current?.focus();
    }
  }, [typing]);
  const shown = bson(value);
  const stored = env.compare ? getPath(env.stored, path) : undefined;
  const edited = env.compare && !sameJson(stored, value);
  // The innermost field wins: the event does not reach the enclosing field or card.
  const onContextMenu = (e: MouseEvent) => {
    e.stopPropagation();
    env.menus.field(e, env.row, path, value);
  };
  if (shown) {
    // Like a changed grid cell: the stored value struck through before the new one.
    const was = edited && stored !== undefined ? bson(stored) : null;
    // Only a one-line scalar of an editable card is edited in place.
    const text = env.commit && editable ? plainText(value) : undefined;
    const start = () => setTyping(true);
    return (
      // biome-ignore lint/a11y/noStaticElementInteractions: the context menu is a pointer shortcut; Copy buttons cover the keyboard.
      <div
        className={edited ? "doc-field edited" : "doc-field"}
        onContextMenu={onContextMenu}
      >
        <span className="doc-key">{name}:</span>{" "}
        {was && (
          <>
            <span className="doc-was">{was.text}</span>{" "}
          </>
        )}
        {typing && text !== undefined ? (
          <ValueInput
            initial={text}
            onDone={(typed, byKey) => {
              refocus.current = byKey;
              setTyping(false);
              if (typed !== null) env.commit?.(path, typed);
            }}
          />
        ) : text !== undefined ? (
          <button
            ref={button}
            type="button"
            className={`doc-value bson-${shown.cls}`}
            title={t("doc.editHint")}
            onDoubleClick={start}
            onKeyDown={(e) => {
              if (e.key !== "Enter" && e.key !== "F2") return;
              e.preventDefault();
              start();
            }}
          >
            {shown.text}
          </button>
        ) : (
          <span className={`bson-${shown.cls}`}>{shown.text}</span>
        )}
        {shown.hint && <span className="bson-hint"> {shown.hint}</span>}
      </div>
    );
  }
  // bson() returns null only for arrays and plain objects.
  const obj = value as object;
  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: the context menu is a pointer shortcut; Copy buttons cover the keyboard.
    <div className="doc-field" onContextMenu={onContextMenu}>
      <button
        type="button"
        className={edited ? "doc-toggle edited" : "doc-toggle"}
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        <span className="twisty">
          <Icon name="chevron" />
        </span>
        <span className="doc-key">{name}:</span>{" "}
        {Array.isArray(obj)
          ? t("doc.array", { n: obj.length })
          : t("doc.object", { n: Object.keys(obj).length })}
      </button>
      {open && (
        <div className="doc-nested">
          {Object.entries(obj).map(([k, v]) => (
            <Field
              key={k}
              name={k}
              path={`${path}.${k}`}
              value={v}
              env={env}
              editable={editable && addressable(k)}
            />
          ))}
        </div>
      )}
    </div>
  );
}

type SelectKeys = { ctrlKey: boolean; metaKey: boolean; shiftKey: boolean };

/**
 * What the cards ask of the view. It is one object for the view's lifetime, so a card
 * re-renders only when its own document, marks or selection change.
 */
interface CardActions {
  menus: Menus;
  commit: (row: number, path: string, text: string) => void;
  select: (row: number, e: SelectKeys) => void;
  remove: (row: number) => void;
}

/** `shown` is the document as it will be once the pending changes are applied. */
const DocCard = memo(function DocCard({
  row,
  shown,
  stored,
  compare,
  editable,
  selectable,
  selected,
  deleted,
  found,
  actions,
}: {
  row: number;
  shown: unknown;
  /** The stored document, to tell which fields changed. */
  stored: unknown;
  compare: boolean;
  /** Fields can be typed into. */
  editable: boolean;
  /** Cards can be selected and deleted; only an editable result has it. */
  selectable: boolean;
  selected: boolean;
  deleted: boolean;
  /** A find match, and the one the search is stepped to. */
  found?: "match" | "current";
  actions: CardActions;
}) {
  const t = useT();
  const env: CardEnv = {
    menus: actions.menus,
    row,
    stored,
    compare,
    commit: editable
      ? (path, text) => actions.commit(row, path, text)
      : undefined,
  };
  const select = selectable
    ? {
        selected,
        deleted,
        onSelect: (e: SelectKeys) => actions.select(row, e),
        onDelete: () => actions.remove(row),
      }
    : undefined;
  const className = [
    "doc-card",
    select?.selected && "selected",
    select?.deleted && "deleted",
    found && "found",
    found === "current" && "found-current",
  ]
    .filter(Boolean)
    .join(" ");
  const card = select && {
    role: "option" as const,
    "aria-selected": select.selected,
    tabIndex: 0,
    onClick: select.onSelect,
    onKeyDown: (e: KeyboardEvent) => {
      // Keys inside a field (its input, its buttons) are the field's own.
      if (e.target !== e.currentTarget) return;
      if (isDeleteKey(e)) select.onDelete();
      else if (e.key === "Enter" || e.key === " ") select.onSelect(e);
      else return;
      e.preventDefault();
    },
  };
  return (
    <article
      className={className}
      data-doc={env.row}
      onContextMenu={(e) => env.menus.doc(e, env.row)}
      {...card}
    >
      <span className="doc-copy">
        <IconButton
          icon="copy"
          label={t("doc.copyJson")}
          onClick={() =>
            navigator.clipboard.writeText(
              JSON.stringify(relaxed(shown), null, 2),
            )
          }
        />
      </span>
      {Object.entries(shown as object).map(([k, v]) => (
        <Field
          key={k}
          name={k}
          path={k}
          value={v}
          env={env}
          editable={k !== "_id" && addressable(k)}
        />
      ))}
    </article>
  );
});

/** A result without documents; one array, so the memos over it keep. */
const NO_DOCS: unknown[] = [];

const num = (n: number) => n.toLocaleString(locale());

/** `1 – 100 of ~1,234`: the documents shown, and the total once it is known (`~` an estimate, `+` at least). */
function rangeText(
  { page, pageSize, total, totalKind }: DocPaging,
  shown: number,
  t: ReturnType<typeof useT>,
) {
  const from = page * pageSize + (shown > 0 ? 1 : 0);
  const range = { from: num(from), to: num(page * pageSize + shown) };
  if (total === undefined) return t("mongoshell.range", range);
  const text = `${totalKind === "estimate" ? "~" : ""}${num(total)}${totalKind === "atLeast" ? "+" : ""}`;
  return t("mongoshell.rangeOf", { ...range, total: text });
}

/** Why a total is not exact. */
function totalTip({ total, totalKind }: DocPaging, t: ReturnType<typeof useT>) {
  if (total === undefined) return undefined;
  if (totalKind === "estimate") return t("mongoshell.estimateTip");
  return totalKind === "atLeast" ? t("mongoshell.atLeastTip") : undefined;
}

/** Compass-style document list for MongoDB results, with JSON and table views. */
export function DocumentView({
  result,
  font,
  conn,
  db,
  query,
  host,
  editing,
  paging,
  status,
}: {
  result: QueryResult;
  /** For the Table view's grid canvas. */
  font: PanelFont;
  /** Where the result came from, for document menus. */
  conn: Connection;
  db?: string;
  /** The query text that produced `result`. */
  query: string;
  host: Host;
  /** Present when the documents can be edited in place. */
  editing: Editing | null;
  /** Present when `result` is one page of a longer result. */
  paging?: DocPaging;
  /** The run's state and the result's facts, at the right end of the toolbar. */
  status?: ReactNode;
}) {
  const docs = result.documents ?? NO_DOCS;
  const pending = editing?.pending ?? NO_CHANGES;
  // A row without changes keeps its stored document object, so its texts are printed once.
  const shownDocs = useMemo(
    () => docs.map((doc, row) => effective(doc, pending, row)),
    [docs, pending],
  );
  const [view, setView] = useState<View>("list");
  const [seen, setSeen] = useState(result);
  // Rows (positions in the result) of the selected cards, and where a Shift-click range starts.
  const [selected, setSelected] = useState<ReadonlySet<number>>(new Set());
  const anchor = useRef(-1);
  if (seen !== result) {
    // A new page or run starts unselected; the view choice stays.
    setSeen(result);
    setSelected(new Set());
  }
  const [menu, setMenu] = useState<{
    x: number;
    y: number;
    items: MenuEntry[];
  } | null>(null);
  const closeMenu = useCallback(() => setMenu(null), []);
  const ctx = { conn, db, query, host };
  // Find (Ctrl+F): the documents whose text holds the query, in the list and JSON views.
  const t = useT();
  useKeymap();
  const root = useRef<HTMLDivElement>(null);
  const [find, setFind] = useState<{
    query: string;
    at: number;
    tick: number;
  } | null>(null);
  const needle = useDeferredValue(find?.query ?? "").toLowerCase();
  const matches = useMemo(
    () =>
      needle
        ? shownDocs.flatMap((doc, row) =>
            docFindText(doc).includes(needle) ? [row] : [],
          )
        : [],
    [needle, shownDocs],
  );
  const matchRows = useMemo(() => new Set(matches), [matches]);
  const current = Math.min(find?.at ?? 0, Math.max(0, matches.length - 1));
  const currentRow = find && view !== "table" ? matches[current] : undefined;
  const foundAt = (row: number) =>
    !find || view === "table"
      ? undefined
      : row === currentRow
        ? "current"
        : matchRows.has(row)
          ? "match"
          : undefined;
  // Stepping to a match scrolls its card into view. The find reads the page that is loaded.
  // biome-ignore lint/correctness/useExhaustiveDependencies: runs once the view is rendered.
  useEffect(() => {
    if (currentRow === undefined) return;
    root.current
      ?.querySelector(`[data-doc="${currentRow}"]`)
      ?.scrollIntoView({ block: "nearest" });
  }, [currentRow, view]);
  const closeFind = () => {
    setFind(null);
    root.current?.focus();
  };
  const editItems = (row: number, path?: string) =>
    editing ? docEditEntries(ctx, editing, row, docs[row], path) : [];
  const menus: Menus = {
    field: (e, row, path, value) => {
      e.preventDefault();
      setMenu({
        x: e.clientX,
        y: e.clientY,
        items: joinGroups(
          editItems(row, path),
          fieldEntries(ctx, path, value, [shownDocs[row]]),
        ),
      });
    },
    doc: (e, row) => {
      e.preventDefault();
      setMenu({
        x: e.clientX,
        y: e.clientY,
        items: joinGroups(
          editItems(row),
          documentEntries(ctx, [shownDocs[row]]),
        ),
      });
    },
  };
  // Rows of the table view number on from the pages before.
  const offset = paging ? paging.page * paging.pageSize : 0;

  const select = (row: number, e: SelectKeys) => {
    const toggle = e.ctrlKey || e.metaKey;
    const rows = new Set(toggle ? selected : []);
    if (e.shiftKey && anchor.current >= 0) {
      const [from, to] = [anchor.current, row].sort((a, b) => a - b);
      for (let r = from; r <= to; r++) rows.add(r);
    } else {
      if (toggle && selected.has(row)) rows.delete(row);
      else rows.add(row);
      anchor.current = row;
    }
    setSelected(rows);
  };
  // Delete acts on the selected cards of this page, or on the focused one when it is not selected.
  const remove = (row: number) => {
    if (!editing) return;
    const rows = selected.has(row) ? [...selected] : [row];
    editing.setPending(toggleDeleted(editing.pending, rows));
  };
  // Typed text becomes the field's new value in the type of the stored one, or is refused.
  const commit = (row: number, path: string, text: string) => {
    if (!editing) return;
    const { target, setPending } = editing;
    if (text === plainText(getPath(docs[row], path))) {
      // Back to what the server has: no change to apply.
      if (pending.cells.get(row)?.has(path))
        setPending(setCell(pending, row, path, REVERT));
      return;
    }
    try {
      setPending(setCell(pending, row, path, target.fromText(row, path, text)));
    } catch (e) {
      host.notify(e instanceof Error ? e.message : String(e), "error");
    }
  };
  // The cards call this render's handlers through one lasting object (see CardActions).
  const latest: CardActions = { menus, commit, select, remove };
  const handlers = useRef(latest);
  handlers.current = latest;
  const actions = useMemo<CardActions>(
    () => ({
      menus: {
        field: (e, row, path, value) =>
          handlers.current.menus.field(e, row, path, value),
        doc: (e, row) => handlers.current.menus.doc(e, row),
      },
      commit: (row, path, text) => handlers.current.commit(row, path, text),
      select: (row, e) => handlers.current.select(row, e),
      remove: (row) => handlers.current.remove(row),
    }),
    [],
  );

  let body: ReactNode;
  if (view === "table") {
    body = (
      <ResultGrid
        key={result.columns.join("\0")}
        result={result}
        font={font}
        rowOffset={offset}
        onWheelPage={
          paging && !paging.busy
            ? (by) => {
                if (by > 0 ? paging.hasMore : paging.page > 0)
                  paging.onPage(paging.page + by);
              }
            : undefined
        }
        edit={gridEdit(editing, host)}
        menu={(at) =>
          joinGroups(
            [
              ...gridEditEntries(editing, at),
              ...(editing && docs[at.row] !== undefined
                ? documentEditEntries(ctx, editing, at.row, docs[at.row])
                : []),
            ],
            gridEntries(ctx, docs, result.columns, at),
          )
        }
      />
    );
  } else if (docs.length === 0) {
    body = <p className="placeholder">{t("mongoshell.noDocuments")}</p>;
  } else if (view === "json") {
    // Each document is its own element so it can have a menu; the text reads as one JSON array.
    body = (
      <pre className="doc-json">
        {"[\n"}
        {docs.map((_, i) => {
          const row = i;
          const mark = pending.deleted.has(row)
            ? "deleted"
            : pending.cells.has(row) || pending.replaced.has(row)
              ? "edited"
              : undefined;
          const found = foundAt(row);
          return (
            // biome-ignore lint/a11y/noStaticElementInteractions: the context menu is a pointer shortcut; the list view has a copy button.
            <span
              key={row}
              data-doc={row}
              className={
                [mark, found && "found", found === "current" && "found-current"]
                  .filter(Boolean)
                  .join(" ") || undefined
              }
              onContextMenu={(e) => menus.doc(e, row)}
            >
              {docJsonText(shownDocs[row])}
              {i < docs.length - 1 ? ",\n" : "\n"}
            </span>
          );
        })}
        {"]"}
      </pre>
    );
  } else {
    body = (
      <div
        className="doc-list"
        {...(editing && { ...LISTBOX, "aria-label": t("doc.documents") })}
      >
        {docs.map((doc, i) => {
          const row = i;
          const deleted = pending.deleted.has(row);
          const replaced = pending.replaced.has(row);
          return (
            <DocCard
              found={foundAt(row)}
              key={row}
              row={row}
              shown={shownDocs[row]}
              stored={doc}
              compare={pending.cells.has(row) || replaced}
              // A replaced document is changed through Edit document (JSON) again.
              editable={!!editing && !deleted && !replaced}
              selectable={!!editing}
              selected={selected.has(row)}
              deleted={deleted}
              actions={actions}
            />
          );
        })}
      </div>
    );
  }

  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: Ctrl+F is a shortcut for the Find button.
    <div
      className="docs"
      ref={root}
      tabIndex={-1}
      onKeyDown={(e) => {
        // The Table view's grid has its own Find.
        if (view === "table" || !pressed(e, "common.findResults", conn.kind)) {
          return;
        }
        e.preventDefault();
        setFind((f) => ({
          query: f?.query ?? "",
          at: f?.at ?? 0,
          tick: (f?.tick ?? 0) + 1,
        }));
      }}
    >
      <div className="docs-bar">
        {view !== "table" &&
          (find ? (
            // The open find field takes the place of the search button.
            <FindBar
              query={find.query}
              onQuery={(query) => setFind({ ...find, query, at: 0 })}
              matches={matches.length}
              current={current}
              onStep={(by) =>
                setFind({ ...find, at: stepIndex(current, by, matches.length) })
              }
              onClose={closeFind}
              placeholder={t("results.findDocs")}
              focusTick={find.tick}
            />
          ) : (
            <button
              type="button"
              className="btn compact ghost square"
              title={tip(t("results.find"), "common.findResults")}
              aria-label={t("results.find")}
              onClick={() => setFind({ query: "", at: 0, tick: 0 })}
            >
              <Icon name="search" />
            </button>
          ))}
        <span className="spacer" />
        {paging ? (
          <>
            <select
              aria-label={t("mongoshell.pageSize")}
              value={paging.pageSize}
              disabled={paging.busy}
              onChange={(e) => paging.onSize(Number(e.target.value))}
            >
              {[...new Set([...PAGE_SIZES, paging.pageSize])]
                .sort((x, y) => x - y)
                .map((n) => (
                  <option key={n} value={n}>
                    {n}
                  </option>
                ))}
            </select>
            <span className="muted" title={totalTip(paging, t)}>
              {rangeText(paging, docs.length, t)}
            </span>
            <IconButton
              icon="back"
              label={t("run.prevPage")}
              disabled={paging.busy || paging.page === 0}
              onClick={() => paging.onPage(paging.page - 1)}
            />
            <IconButton
              icon="chevron"
              label={t("run.nextPage")}
              disabled={paging.busy || !paging.hasMore}
              onClick={() => paging.onPage(paging.page + 1)}
            />
          </>
        ) : (
          <span className="muted">
            {docs.length === 1
              ? t("mongoshell.docs1")
              : t("mongoshell.docs", {
                  n: docs.length.toLocaleString(locale()),
                })}
            {result.truncated && "+"}
          </span>
        )}
        <ExportButton source={{ conn, db, query, host }} />
        <fieldset className="segmented" aria-label={t("doc.viewAria")}>
          {VIEWS.map(([v, label]) => (
            <button
              key={v}
              type="button"
              aria-pressed={view === v}
              onClick={() => setView(v)}
            >
              {t(label)}
            </button>
          ))}
        </fieldset>
        {status}
      </div>
      {body}
      {menu && (
        <ContextMenu
          x={menu.x}
          y={menu.y}
          items={menu.items}
          onClose={closeMenu}
        />
      )}
    </div>
  );
}
