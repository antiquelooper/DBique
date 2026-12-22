import {
  type RefObject,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import {
  changeCount,
  type EditContext,
  type Editing,
  type EditSupport,
  emptyRequired,
  hasChanges,
  NO_CHANGES,
  type Pending,
  REVERT,
  removeAdded,
  setAdded,
  setCell,
  toggleDeleted,
} from "../../lib/editing";
import type { Host } from "../../lib/host";
import { locale, t, useLang } from "../../lib/i18n";
import { pressed, shortcutFree, tip, useKeymap } from "../../lib/keymap";
import { confirmProduction } from "../../lib/protect";
import type { Connection } from "../../lib/types";
import { toAppError } from "../../lib/util";
import { LANGUAGE } from "../../monaco";
import { CodePreview } from "../CodePreview";
import type { MenuEntry } from "../ContextMenu";
import { ENGINE_EDITING } from "../editing";
import { Icon } from "../Icon";
import type { GridEdit, GridMenuAt } from "./ResultGrid";

/**
 * Edit state of one result: asks the engine once per result whether it can be
 * edited, keeps the pending changes, and drops them when a new result arrives.
 * `onDirty` hears whether unapplied changes exist.
 */
export function useResultEditing(
  ctx: EditContext | null,
  onDirty: (dirty: boolean) => void,
): {
  support: EditSupport | null;
  editing: Editing | null;
} {
  const [support, setSupport] = useState<EditSupport | null>(null);
  const [pending, setPending] = useState<Pending>(NO_CHANGES);
  const result = ctx?.result;
  const readOnly = ctx?.conn.readOnly === true;
  // The context object is new every render; only a new result (or connection) asks again.
  const live = useRef(ctx);
  live.current = ctx;

  useEffect(() => {
    setPending(NO_CHANGES);
    setSupport(null);
    const c = live.current;
    const engine = c && ENGINE_EDITING[c.conn.kind];
    if (!c || !result || !engine) return;
    // The backend refuses the writes anyway; saying so here keeps the grid from
    // offering edits that could only fail at Apply.
    if (readOnly) {
      setSupport({ readOnly: t("run.connReadOnly") });
      return;
    }
    let alive = true;
    engine.prepare(c).then(
      (s) => alive && setSupport(s),
      (e) => alive && setSupport({ readOnly: toAppError(e).message }),
    );
    return () => {
      alive = false;
    };
  }, [result, readOnly]);

  useEffect(() => onDirty(hasChanges(pending)), [pending, onDirty]);

  const editing =
    support && "target" in support
      ? { target: support.target, pending, setPending }
      : null;
  return { support, editing };
}

/** Editing items for a right-click on cells: `cells` are [row, key] pairs (key null = not editable). */
function editMenuEntries(
  editing: Editing,
  rows: readonly number[],
  cells: readonly (readonly [number, string | null])[],
): MenuEntry[] {
  const { target, pending, setPending } = editing;
  const editable = cells.filter(
    (c): c is readonly [number, string] =>
      c[1] !== null && !pending.deleted.has(c[0]),
  );
  const changed = editable.filter(([r, k]) => pending.cells.get(r)?.has(k));
  const allDeleted =
    rows.length > 0 && rows.every((r) => pending.deleted.has(r));
  const many = rows.length !== 1;
  const n = rows.length.toLocaleString(locale());
  const items: MenuEntry[] = [];
  const { nullable } = target;
  if (
    nullable &&
    editable.length > 0 &&
    editable.every(([, k]) => nullable(k))
  ) {
    items.push({
      label: t("edit.setNull"),
      onSelect: () =>
        setPending(
          editable.reduce((p, [r, k]) => setCell(p, r, k, null), pending),
        ),
    });
  }
  if (changed.length > 0) {
    items.push({
      label:
        changed.length === 1
          ? t("edit.revertCell")
          : t("edit.revertCells", { n: changed.length }),
      onSelect: () =>
        setPending(
          changed.reduce((p, [r, k]) => setCell(p, r, k, REVERT), pending),
        ),
    });
  }
  if (rows.length > 0) {
    items.push({
      label: t(
        allDeleted
          ? many
            ? "edit.restoreRows"
            : "edit.restoreRow"
          : many
            ? "edit.deleteRows"
            : "edit.deleteRow",
        { n },
      ),
      danger: !allDeleted,
      onSelect: () => setPending(toggleDeleted(pending, rows)),
    });
  }
  return items;
}

/** Right-click items on new rows: `fresh` are their numbers, `cols` the grid columns picked. */
function newRowEntries(
  { target, pending, setPending }: Editing,
  fresh: readonly number[],
  cols: readonly number[],
): MenuEntry[] {
  const keys = cols.map(target.gridKey).filter((k): k is string => k !== null);
  // The cells of `keys` in every picked row, all set to one value.
  const fill = (value: null | typeof REVERT) => () =>
    setPending(
      fresh.reduce(
        (p, at) => keys.reduce((q, k) => setAdded(q, at, k, value), p),
        pending,
      ),
    );
  const items: MenuEntry[] = [];
  if (keys.length > 0 && keys.every((k) => target.insert?.nullable(k))) {
    items.push({ label: t("edit.setNull"), onSelect: fill(null) });
  }
  if (fresh.some((at) => keys.some((k) => pending.added[at]?.has(k)))) {
    items.push({ label: t("edit.clearCell"), onSelect: fill(REVERT) });
  }
  items.push({
    label: t(fresh.length === 1 ? "edit.removeRow" : "edit.removeRows", {
      n: fresh.length.toLocaleString(locale()),
    }),
    danger: true,
    onSelect: () => setPending(removeAdded(pending, fresh)),
  });
  return items;
}

/**
 * Notices sit in the window's bottom-right corner, where the bar's buttons are. While the bar
 * shows, they stack above it instead (`--notice-lift`, read by `.notices`), so a failed apply's
 * message never hides Discard or Review.
 */
function useNoticeLift(bar: RefObject<HTMLElement | null>, on: boolean) {
  useLayoutEffect(() => {
    const el = bar.current;
    if (!on || !el) return;
    const root = document.documentElement.style;
    const lift = () =>
      root.setProperty(
        "--notice-lift",
        `${Math.max(0, window.innerHeight - el.getBoundingClientRect().top)}px`,
      );
    lift();
    const resized = new ResizeObserver(lift);
    resized.observe(el);
    window.addEventListener("resize", lift);
    return () => {
      resized.disconnect();
      window.removeEventListener("resize", lift);
      root.removeProperty("--notice-lift");
    };
  }, [bar, on]);
}

/** "1 new row, 3 cells changed · 1 to delete [Discard] [Review & apply…]", under an edited result. */
export function EditBar({
  editing,
  conn,
  host,
  active,
  onApplied,
}: {
  editing: Editing;
  /** Whose data the changes go to: a production connection asks once more before applying. */
  conn: Connection;
  host: Host;
  /** The tab is shown: the apply shortcut works. */
  active: boolean;
  /** Changes went in: run the query again. */
  onApplied: () => void;
}) {
  const { target, pending, setPending } = editing;
  const [busy, setBusy] = useState(false);
  useKeymap();
  useLang();
  const { kind } = conn;
  const { cells, replaced, deleted, added } = changeCount(pending);
  const dirty = hasChanges(pending);
  const empty = target.insert ? emptyRequired(pending, target.insert) : 0;

  const review = async () => {
    if (busy || !dirty || empty > 0) return;
    setBusy(true);
    try {
      const text = await target.preview(pending);
      const ok = await host.confirm({
        title: t("edit.applyTitle"),
        message: (
          <>
            {t("edit.applyText")}
            <CodePreview text={text} language={LANGUAGE[kind]} />
          </>
        ),
        confirmLabel: t("common.apply"),
        danger: deleted > 0,
      });
      if (!ok) return;
      if (!(await confirmProduction(host, conn, t("conn.write.applyEdits")))) {
        return;
      }
      const summary = await target.apply(pending);
      setPending(NO_CHANGES);
      host.notify(summary);
      onApplied();
    } catch (e) {
      host.notify(t("edit.failed", { error: toAppError(e).message }), "error");
    } finally {
      setBusy(false);
    }
  };
  const reviewRef = useRef(review);
  reviewRef.current = review;
  const bar = useRef<HTMLDivElement>(null);
  useNoticeLift(bar, active && dirty);

  useEffect(() => {
    if (!active || !dirty) return;
    const onKey = (e: KeyboardEvent) => {
      if (shortcutFree(e) && pressed(e, "common.applyEdits", kind)) {
        e.preventDefault();
        reviewRef.current();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, dirty, kind]);

  if (!dirty) return null;
  const changed = [
    cells > 0 &&
      t(cells === 1 ? "edit.cellOne" : "edit.cellMany", {
        n: cells.toLocaleString(locale()),
      }),
    replaced > 0 &&
      t(replaced === 1 ? "edit.docReplacedOne" : "edit.docReplacedMany", {
        n: replaced.toLocaleString(locale()),
      }),
  ].filter(Boolean);
  return (
    <div className="edit-bar" role="status" ref={bar}>
      {added > 0 && (
        <span className="edit-added">
          {t(added === 1 ? "edit.newRowOne" : "edit.newRowMany", {
            n: added.toLocaleString(locale()),
          })}
        </span>
      )}
      {changed.length > 0 && (
        <span className="edit-changed">{changed.join(" · ")}</span>
      )}
      {deleted > 0 && (
        <span className="edit-deleted">
          {t("edit.toDelete", { n: deleted.toLocaleString(locale()) })}
        </span>
      )}
      {empty > 0 && (
        <span className="edit-empty">
          {t(empty === 1 ? "edit.emptyOne" : "edit.emptyMany", {
            n: empty.toLocaleString(locale()),
          })}
        </span>
      )}
      <span className="spacer" />
      <button
        type="button"
        className="btn"
        disabled={busy}
        onClick={() => setPending(NO_CHANGES)}
      >
        <Icon name="undo" />
        {t("common.discard")}
      </button>
      <button
        type="button"
        className="btn primary"
        disabled={busy || empty > 0}
        title={tip(t("keymap.tipReview"), "common.applyEdits")}
        onClick={review}
      >
        <Icon name="check" />
        {t("edit.review")}
      </button>
    </div>
  );
}

/** The grid's view of `editing`; undefined for a read-only result. */
export function gridEdit(
  editing: Editing | null,
  host: Host,
): GridEdit | undefined {
  return editing
    ? {
        target: editing.target,
        pending: editing.pending,
        onChange: editing.setPending,
        newRowMenu: (fresh, cols) => newRowEntries(editing, fresh, cols),
        onReject: (message) => host.notify(message, "error"),
        onBlocked: (message) => host.notify(message),
      }
    : undefined;
}

/** Editing items for a grid right-click (none on a header or a read-only result). */
export function gridEditEntries(
  editing: Editing | null,
  at: GridMenuAt,
): MenuEntry[] {
  if (!editing || at.row < 0) return [];
  return editMenuEntries(
    editing,
    at.rows,
    at.rows.flatMap((r) =>
      at.cols.map((c) => [r, editing.target.gridKey(c)] as const),
    ),
  );
}
