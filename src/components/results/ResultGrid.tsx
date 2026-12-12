import {
  CompactSelection,
  DataEditor,
  type DataEditorProps,
  type DataEditorRef,
  type EditableGridCell,
  type GridCell,
  GridCellKind,
  type GridColumn,
  type GridSelection,
  getMiddleCenterBias,
  type Item,
  type ProvideEditorCallback,
  type ProvideEditorComponent,
  type TextCell,
  TextCellEntry,
  type Theme,
} from "@glideapps/glide-data-grid";
import "@glideapps/glide-data-grid/dist/index.css";
import {
  type ChangeEvent,
  type KeyboardEvent,
  type ReactNode,
  useCallback,
  useDeferredValue,
  useEffect,
  useMemo,
  useRef,
  useState,
  type WheelEvent,
} from "react";
import {
  type EditTarget,
  type Pending,
  REVERT,
  setCell,
  toggleDeleted,
} from "../../lib/editing";
import { familyList, type PanelFont } from "../../lib/fonts";
import { useLang, useT } from "../../lib/i18n";
import { pressed, tip, useKeymap } from "../../lib/keymap";
import { useDark } from "../../lib/theme";
import type { QueryResult } from "../../lib/types";
import { wheelTurnsPage } from "../../lib/wheelPage";
import { ContextMenu, type MenuEntry } from "../ContextMenu";
import { Icon } from "../Icon";
import { useStored } from "../Splitter";
import {
  ExportButton,
  type ExportSource,
  FindBar,
  stepIndex,
} from "./ResultTools";
import { jsonObject, VALUE_PANEL, ValuePanel } from "./ValuePanel";

/** Where a grid menu opened: `row` is -1 on a column header; `rows`/`cols` are the selection. */
export interface GridMenuAt {
  row: number;
  col: number;
  rows: number[];
  cols: number[];
  /** `rows` × `cols` is exactly the selection: a range of cells, not whole rows or columns. */
  range: boolean;
}

const NO_SELECTION: GridSelection = {
  rows: CompactSelection.empty(),
  columns: CompactSelection.empty(),
};

const span = (start: number, length: number) =>
  Array.from({ length }, (_, i) => start + i);

/** Selected rows and columns: whole rows/columns first, else the current range. */
function selected(sel: GridSelection): { rows: number[]; cols: number[] } {
  const range = sel.current?.range;
  return {
    rows:
      sel.rows.length > 0
        ? sel.rows.toArray()
        : range
          ? span(range.y, range.height)
          : [],
    cols:
      sel.columns.length > 0
        ? sel.columns.toArray()
        : range
          ? span(range.x, range.width)
          : [],
  };
}

function contains(sel: GridSelection, col: number, row: number): boolean {
  const r = sel.current?.range;
  return (
    sel.rows.hasIndex(row) ||
    sel.columns.hasIndex(col) ||
    (!!r &&
      col >= r.x &&
      col < r.x + r.width &&
      row >= r.y &&
      row < r.y + r.height)
  );
}

/** Long values (binary hex, big documents) are cut for drawing; copy, Ctrl+C and the overlay keep the full text. */
const MAX_DISPLAY = 500;

// The corner selects every row on a click, like a spreadsheet's; Glide's checkbox there only
// shows on hover and reads as a stray control, so it is not drawn.
const drawHeader: DataEditorProps["drawHeader"] = (args, draw) => {
  const c = args.column;
  if (!("rowMarker" in c) || c.rowMarker === undefined) draw();
};

/** Objects and arrays render as compact JSON. */
export const cellText = (v: unknown) =>
  typeof v === "object" ? JSON.stringify(v) : String(v);

/**
 * Editor for editable text cells. Glide's own one saves the value it last rendered, so an Enter
 * right after typing, or one that ends a Korean/Japanese IME composition, can save the old text.
 * This one hands over the textarea's current value.
 */
const TextEditor: ProvideEditorComponent<TextCell> = ({
  value,
  onChange,
  onFinishedEditing,
  isHighlighted,
  validatedSelection,
}) => (
  <TextCellEntry
    highlight={isHighlighted}
    altNewline
    value={value.data}
    validatedSelection={validatedSelection}
    onChange={(e: ChangeEvent<HTMLTextAreaElement>) =>
      onChange({ ...value, data: e.target.value })
    }
    onKeyDown={(e: KeyboardEvent<HTMLTextAreaElement>) => {
      if (e.nativeEvent.isComposing) {
        // Not for Glide either: its handler would end editing mid-composition.
        e.stopPropagation();
        return;
      }
      const save = (move: readonly [-1 | 0 | 1, -1 | 0 | 1]) => {
        e.preventDefault();
        onFinishedEditing({ ...value, data: e.currentTarget.value }, move);
      };
      if (e.key === "Enter" && !e.shiftKey) save([0, 1]);
      else if (e.key === "Tab") save([e.shiftKey ? -1 : 1, 0]);
    }}
  />
);
const provideEditor: ProvideEditorCallback<GridCell> = (cell) =>
  cell.kind === GridCellKind.Text && !cell.readonly
    ? (TextEditor as ProvideEditorComponent<GridCell>)
    : undefined;

function guessWidth(result: QueryResult, col: number, size: number): number {
  let chars = result.columns[col].length;
  for (let r = 0; r < Math.min(result.rows.length, 100); r++) {
    const v = result.rows[r][col];
    if (v != null) chars = Math.max(chars, cellText(v).length);
  }
  // ~7px per character at the 13px default; scale with the font.
  const scale = size / 13;
  return Math.round(
    Math.min(360 * scale, Math.max(64 * scale, (chars * 7 + 24) * scale)),
  );
}

/**
 * A color token as the canvas needs it. The translucent tokens (--hover, --sel, --find, ...)
 * would paint straight onto the canvas's empty background, so they are mixed over the page
 * ground (--bg) into the opaque color the eye sees; opaque tokens pass through.
 */
function solidColor(css: CSSStyleDeclaration, name: string): string {
  const value = css.getPropertyValue(name).trim();
  const c = value.match(/^rgba\((\d+),\s*(\d+),\s*(\d+),\s*([\d.]+)\)$/);
  const g = css
    .getPropertyValue("--bg")
    .trim()
    .match(/^#(..)(..)(..)$/);
  if (!c || !g) return value;
  const alpha = Number(c[4]);
  const mix = (i: number) =>
    Math.round(Number(c[i]) * alpha + Number.parseInt(g[i], 16) * (1 - alpha))
      .toString(16)
      .padStart(2, "0");
  return `#${mix(1)}${mix(2)}${mix(3)}`;
}

/** The canvas cannot use CSS variables, so resolve them per color scheme and font. */
function readTheme({ family, size }: PanelFont): Partial<Theme> {
  const css = getComputedStyle(document.documentElement);
  const v = (name: string) => css.getPropertyValue(name).trim();
  const solid = (name: string) => solidColor(css, name);
  const bg = v("--bg");
  const list = familyList(family);
  return {
    // Selection is neutral: a strong ring (and the selected header's fill) with a soft fill inside.
    accentColor: v("--text-strong"),
    accentFg: bg,
    accentLight: solid("--sel"),
    textDark: v("--text"),
    textMedium: v("--muted"),
    textLight: v("--faint"),
    textBubble: v("--text"),
    textHeader: v("--muted"),
    textHeaderSelected: bg,
    bgIconHeader: v("--muted"),
    fgIconHeader: bg,
    bgCell: bg,
    bgCellMedium: v("--bg-alt"),
    bgHeader: bg,
    bgHeaderHasFocus: solid("--hover"),
    bgHeaderHovered: solid("--hover"),
    bgBubble: v("--bg-alt"),
    bgBubbleSelected: bg,
    bgSearchResult: solid("--find"),
    borderColor: v("--border"),
    horizontalBorderColor: v("--border"),
    drilldownBorder: v("--border"),
    // Links are text with no hue.
    linkColor: v("--text"),
    fontFamily: list ? `${list}, ${v("--font-ui-base")}` : v("--font-ui-base"),
    baseFontStyle: `${size}px`,
    headerFontStyle: `600 ${Math.round((size * 12) / 13)}px`,
    markerFontStyle: `${Math.round((size * 11) / 13)}px`,
    editorFontSize: `${size}px`,
    cellHorizontalPadding: 8,
    cellVerticalPadding: 3,
  };
}

/** Grid editing: the engine's target and the changes not yet applied. */
export interface GridEdit {
  target: EditTarget;
  pending: Pending;
  onChange: (p: Pending) => void;
  /** An edit the engine refused (e.g. text that is not a number for a number field). */
  onReject: (message: string) => void;
}

/** Long values and JSON open the value panel on double-click instead of the cell viewer. */
const LONG_VALUE = 120;
const worthPanel = (v: unknown) =>
  (typeof v === "object" && v !== null) ||
  (typeof v === "string" &&
    (v.length > LONG_VALUE || v.includes("\n") || !!jsonObject(v)));

/** Just this cell selected. */
const cellSelection = (col: number, row: number): GridSelection => ({
  ...NO_SELECTION,
  current: {
    cell: [col, row],
    range: { x: col, y: row, width: 1, height: 1 },
    rangeStack: [],
  },
});

/**
 * Remount (key) per result so column widths reset. `font.family` is already resolved (blank = default).
 * The toolbar above the grid has Find, the value panel, Rows / Columns and Export.
 */
export function ResultGrid({
  result,
  font,
  menu,
  edit,
  opens,
  rowOffset = 0,
  onWheelPage,
  source,
  status,
}: {
  result: QueryResult;
  font: PanelFont;
  /** Rows before the first one shown (a later page of a paged result): numbers the rows on. */
  rowOffset?: number;
  /**
   * A paged result: the wheel past the last row asks for the next page (1), above the first row
   * for the previous one (-1). Absent while a page loads or when not paged.
   */
  onWheelPage?: (by: 1 | -1) => void;
  /** Right-click items for a cell or header; none = no menu. */
  menu?: (at: GridMenuAt) => MenuEntry[];
  /** Present when the result can be edited in place. */
  edit?: GridEdit;
  /**
   * Double-clicking (or Enter on) a cell whose value passes `test` calls `open` instead of showing the
   * cell viewer; other cells keep the viewer. For results whose values can name something to open.
   */
  opens?: { test: (value: unknown) => boolean; open: (value: unknown) => void };
  /** Present when the statement can run again to export the whole result (not Redis). */
  source?: ExportSource;
  /** The run's state and the result's facts, at the right end of the toolbar. */
  status?: ReactNode;
}) {
  const t = useT();
  useKeymap();
  const lang = useLang();
  const opensTest = opens?.test;
  const grid = useRef<DataEditorRef>(null);
  const [selection, setSelection] = useState<GridSelection>(NO_SELECTION);
  const [menuAt, setMenuAt] = useState<{
    x: number;
    y: number;
    items: MenuEntry[];
  } | null>(null);
  const closeMenu = useCallback(() => setMenuAt(null), []);
  const openMenu = (x: number, y: number, at: GridMenuAt) => {
    const items = menu?.(at) ?? [];
    if (items.length > 0) setMenuAt({ x, y, items });
  };
  const dark = useDark();
  // biome-ignore lint/correctness/useExhaustiveDependencies: readTheme reads CSS variables that change with the color scheme.
  const theme = useMemo(() => readTheme(font), [dark, font.family, font.size]);
  // biome-ignore lint/correctness/useExhaustiveDependencies: the colors follow the color scheme.
  const marks = useMemo(() => {
    const css = getComputedStyle(document.documentElement);
    const v = (name: string) => css.getPropertyValue(name).trim();
    return {
      edited: solidColor(css, "--edited"),
      deleted: solidColor(css, "--deleted-row"),
      find: solidColor(css, "--find"),
      findCurrent: solidColor(css, "--find-current"),
      danger: v("--danger"),
      warn: v("--warn"),
    };
  }, [dark]);
  const initialWidths = useMemo(
    () => result.columns.map((_, i) => guessWidth(result, i, font.size)),
    [result, font.size],
  );
  const [widths, setWidths] = useState<Record<number, number>>({});
  const columns = useMemo<GridColumn[]>(
    () =>
      result.columns.map((title, i) => ({
        id: String(i),
        title,
        width: widths[i] ?? initialWidths[i],
      })),
    [result, widths, initialWidths],
  );
  const ncols = result.columns.length;

  // Rows / Columns: one row as a Column | Value table. `null` follows the result (one row is shown
  // that way, more are not); a number is the row the user picked, "off" is the user's no.
  const [pick, setPick] = useState<number | "off" | null>(null);
  const tRow =
    typeof pick === "number" && pick < result.rows.length
      ? pick
      : pick === null && result.rows.length === 1
        ? 0
        : null;
  const [tWidths, setTWidths] = useState<[number, number]>(() => {
    const scale = font.size / 13;
    const chars = Math.max(0, ...result.columns.map((c) => c.length));
    return [
      Math.round(Math.min(280, Math.max(100, chars * 7 + 24)) * scale),
      Math.round(480 * scale),
    ];
  });
  // biome-ignore lint/correctness/useExhaustiveDependencies: the headers follow the language.
  const tColumns = useMemo<GridColumn[]>(
    () => [
      { id: "name", title: t("results.column"), width: tWidths[0] },
      { id: "value", title: t("results.value"), width: tWidths[1] },
    ],
    [tWidths, lang, t],
  );
  // Selected cells mean other things in the other layout.
  const layout = tRow === null ? "grid" : "columns";
  const [seenLayout, setSeenLayout] = useState(layout);
  if (seenLayout !== layout) {
    setSeenLayout(layout);
    setSelection(NO_SELECTION);
  }
  /** The result's cell behind a grid cell; in Column | Value layout the row is the shown one. */
  const dataOf = ([c, r]: Item): Item => (tRow === null ? [c, r] : [r, tRow]);

  const target = edit?.target;
  const pending = edit?.pending;
  /** A cell's value as the grid shows it: a change not yet applied wins over the stored value. */
  const valueAt = useCallback(
    (col: number, row: number) => {
      const key = target?.gridKey(col) ?? null;
      const changes =
        key === null || pending?.deleted.has(row)
          ? undefined
          : pending?.cells.get(row);
      return changes?.has(key ?? "")
        ? { v: changes.get(key ?? ""), changed: true }
        : { v: result.rows[row]?.[col], changed: false };
    },
    [result, target, pending],
  );
  const textAt = useCallback(
    (col: number, row: number) => {
      const { v, changed } = valueAt(col, row);
      if (v == null) return v === null ? "NULL" : "";
      return changed && target ? target.toText(v) : cellText(v);
    },
    [valueAt, target],
  );
  const editableAt = useCallback(
    (col: number, row: number) =>
      (target?.gridKey(col) ?? null) !== null && !pending?.deleted.has(row),
    [target, pending],
  );

  // Find (Ctrl+F): matches in the loaded rows, as `row * ncols + col`.
  const [find, setFind] = useState<{
    query: string;
    at: number;
    tick: number;
  } | null>(null);
  const needle = useDeferredValue(find?.query ?? "").toLowerCase();
  const matches = useMemo(() => {
    const found: number[] = [];
    if (!needle) return found;
    const rows = tRow === null ? span(0, result.rows.length) : [tRow];
    for (const row of rows) {
      for (let col = 0; col < ncols; col++) {
        if (textAt(col, row).toLowerCase().includes(needle))
          found.push(row * ncols + col);
      }
    }
    return found;
  }, [needle, tRow, result, ncols, textAt]);
  const matchSet = useMemo(() => new Set(matches), [matches]);
  const current = Math.min(find?.at ?? 0, Math.max(0, matches.length - 1));
  const currentKey = find && matches.length > 0 ? matches[current] : undefined;
  // Stepping to a match scrolls to it and selects it, so the value panel follows.
  // biome-ignore lint/correctness/useExhaustiveDependencies: only a different current match moves the view.
  useEffect(() => {
    if (currentKey === undefined) return;
    const [col, row] = [currentKey % ncols, Math.floor(currentKey / ncols)];
    const [gc, gr] = tRow === null ? [col, row] : [1, col];
    grid.current?.scrollTo(gc, gr);
    setSelection(cellSelection(gc, gr));
  }, [currentKey]);
  const closeFind = () => {
    setFind(null);
    grid.current?.focus();
  };

  // The value panel follows the focused cell.
  const [valueOpen, setValueOpen] = useStored<boolean>(
    "layout.valuePanel",
    false,
  );
  const [valueWidth, setValueWidth] = useStored(
    "layout.valuePanelWidth",
    VALUE_PANEL.initial,
  );
  const focusCell = selection.current?.cell;
  const focused = focusCell && dataOf(focusCell);
  const shown =
    focused && focused[0] < ncols && focused[1] < result.rows.length
      ? focused
      : undefined;

  const dataCell = useCallback(
    (col: number, row: number): TextCell => {
      const deleted = pending?.deleted.has(row) ?? false;
      const { v, changed } = valueAt(col, row);
      const editable = editableAt(col, row);
      const flat = row * ncols + col;
      const hit =
        flat === currentKey
          ? marks.findCurrent
          : matchSet.has(flat)
            ? marks.find
            : undefined;
      // Deleted rows, find matches and changed cells are tinted; a changed cell shows its new value.
      const tint = deleted
        ? { bgCell: marks.deleted }
        : hit
          ? { bgCell: hit }
          : changed
            ? { bgCell: marks.edited }
            : undefined;
      if (v == null) {
        return {
          kind: GridCellKind.Text,
          data: "",
          displayData: v === null ? "NULL" : "",
          allowOverlay: editable,
          readonly: !editable,
          themeOverride: { textDark: theme.textLight, ...tint },
        };
      }
      const text = changed && target ? target.toText(v) : cellText(v);
      return {
        kind: GridCellKind.Text,
        data: text,
        displayData:
          text.length > MAX_DISPLAY ? `${text.slice(0, MAX_DISPLAY)}…` : text,
        // Ctrl+C copies `displayData` unless this is set, which would copy the cut text.
        copyData: text,
        // Long and JSON values open the value panel instead of the viewer (unless something else claims them).
        allowOverlay: editable || (!opensTest?.(v) && !worthPanel(v)),
        readonly: !editable,
        // BIGINT and DECIMAL arrive as strings and a changed number as editor text, so the column's
        // kind decides; a number cell of a column without a kind (computed in SQLite) still counts.
        contentAlign:
          result.sources?.[col]?.kind === "number" ||
          typeof v === "number" ||
          typeof result.rows[row]?.[col] === "number"
            ? "right"
            : "left",
        themeOverride: tint,
      };
    },
    [
      valueAt,
      editableAt,
      ncols,
      currentKey,
      matchSet,
      marks,
      theme,
      target,
      pending,
      opensTest,
      result,
    ],
  );
  // Changes not yet applied read like a diff: a changed cell shows the stored
  // value struck through in red before the new one, a row to delete is struck through.
  const drawCell = useCallback<NonNullable<DataEditorProps["drawCell"]>>(
    (args, drawContent) => {
      const { ctx, rect, theme: th, col, row, cell } = args;
      if (cell.kind !== GridCellKind.Text || (tRow !== null && col !== 1)) {
        drawContent();
        return;
      }
      const [c, r] = tRow === null ? [col, row] : [row, tRow];
      const deleted = pending?.deleted.has(r) ?? false;
      const changed = !deleted && valueAt(c, r).changed;
      if (!deleted && !changed) {
        drawContent();
        return;
      }
      const font = `${th.baseFontStyle} ${th.fontFamily}`;
      const pad = th.cellHorizontalPadding;
      const right = cell.contentAlign === "right";
      const now = cell.displayData;
      const stored = result.rows[r]?.[c];
      const full =
        stored == null ? (stored === null ? "NULL" : "") : cellText(stored);
      const was =
        full.length > MAX_DISPLAY ? `${full.slice(0, MAX_DISPLAY)}…` : full;
      // Glide sets a cell's text color only when it thinks it changed, so every canvas state
      // touched here is restored; a leaked fill would color the rest of the column.
      ctx.save();
      ctx.font = font;
      const wNow = ctx.measureText(now).width;
      const wWas = ctx.measureText(was).width;
      ctx.restore();
      // Too narrow for both: the new value alone, with a corner mark for the hidden stored one.
      const both = !deleted && !!was && 3 * pad + wWas + wNow <= rect.width;
      if (!both) drawContent();
      ctx.save();
      try {
        ctx.font = font;
        ctx.textBaseline = "middle";
        ctx.textAlign = "left";
        const y = rect.y + rect.height / 2 + getMiddleCenterBias(ctx, font);
        const strike = (x: number, w: number) => {
          ctx.strokeStyle = marks.danger;
          ctx.lineWidth = 1;
          ctx.beginPath();
          ctx.moveTo(x, Math.round(y) + 0.5);
          ctx.lineTo(x + w, Math.round(y) + 0.5);
          ctx.stroke();
        };
        if (deleted) {
          strike(right ? rect.x + rect.width - pad - wNow : rect.x + pad, wNow);
        } else if (!both) {
          ctx.fillStyle = marks.warn;
          ctx.beginPath();
          ctx.moveTo(rect.x, rect.y);
          ctx.lineTo(rect.x + 6, rect.y);
          ctx.lineTo(rect.x, rect.y + 6);
          ctx.fill();
        } else {
          let x = right
            ? rect.x + rect.width - 2 * pad - wNow - wWas
            : rect.x + pad;
          ctx.fillStyle = marks.danger;
          ctx.fillText(was, x, y);
          strike(x, wWas);
          x += wWas + pad;
          ctx.fillStyle = th.textDark;
          ctx.fillText(now, x, y);
        }
      } finally {
        ctx.restore();
      }
    },
    [tRow, pending, valueAt, result, marks],
  );
  const getCellContent = useCallback(
    ([c, r]: Item): GridCell => {
      if (tRow === null) return dataCell(c, r);
      if (c === 1) return { ...dataCell(r, tRow), contentAlign: "left" };
      return {
        kind: GridCellKind.Text,
        data: result.columns[r],
        displayData: result.columns[r],
        allowOverlay: false,
        readonly: true,
        themeOverride: { bgCell: theme.bgCellMedium },
      };
    },
    [tRow, dataCell, result, theme],
  );

  const onCellEdited = (item: Item, cell: EditableGridCell) => {
    const [col, row] = dataOf(item);
    const key = edit?.target.gridKey(col);
    if (!edit || key == null || cell.kind !== GridCellKind.Text) return;
    const original = result.rows[row]?.[col];
    let next: Pending;
    // An empty editor on a NULL cell means '' (nothing typed equals NULL); only a missing field reverts to empty.
    if (
      original !== null &&
      cell.data === (original === undefined ? "" : cellText(original))
    ) {
      // Back to what the server has: no change to apply.
      next = setCell(edit.pending, row, key, REVERT);
    } else {
      try {
        const value = edit.target.fromText(row, key, cell.data);
        next = setCell(edit.pending, row, key, value);
      } catch (e) {
        edit.onReject(e instanceof Error ? e.message : String(e));
        return;
      }
    }
    edit.onChange(next);
  };

  // Delete marks the selected rows (or the focused cell's row) for deletion instead of clearing cells.
  const onDelete = (sel: GridSelection): boolean => {
    if (!edit) return false;
    let rows = tRow === null ? selected(sel).rows : [tRow];
    const cell = sel.current?.cell;
    if (rows.length === 0 && cell) rows = [cell[1]];
    edit.onChange(toggleDeleted(edit.pending, rows));
    return false;
  };

  const canTranspose =
    tRow !== null ||
    (result.rows.length > 0 && selected(selection).rows.length <= 1);
  const toggleTranspose = () =>
    setPick(
      tRow !== null
        ? "off"
        : (focusCell?.[1] ?? selected(selection).rows[0] ?? 0),
    );

  // Turning the page lands at the top of the next page, or the bottom of the previous one.
  const wrap = useRef<HTMLDivElement>(null);
  const lastOffset = useRef(rowOffset);
  const turnedAt = useRef(0);
  const wheelAt = useRef(0);
  useEffect(() => {
    const back = rowOffset < lastOffset.current;
    if (rowOffset === lastOffset.current) return;
    lastOffset.current = rowOffset;
    const scroller = wrap.current?.querySelector(".dvn-scroller");
    if (scroller) scroller.scrollTop = back ? scroller.scrollHeight : 0;
  }, [rowOffset]);
  const wheelPage = (e: WheelEvent<HTMLDivElement>) => {
    if (!onWheelPage || tRow !== null) return;
    const now = performance.now();
    const lastWheel = wheelAt.current;
    wheelAt.current = now;
    if (Math.abs(e.deltaY) <= Math.abs(e.deltaX)) return;
    const s = e.currentTarget.querySelector(".dvn-scroller");
    if (!s) return;
    const down = e.deltaY > 0;
    const atEdge = down
      ? s.scrollTop + s.clientHeight >= s.scrollHeight - 1
      : s.scrollTop <= 0;
    if (!wheelTurnsPage(now, lastWheel, turnedAt.current, atEdge)) return;
    turnedAt.current = now;
    onWheelPage(down ? 1 : -1);
  };
  // Glide sizes the number column by the row count; later pages show longer numbers.
  const markerDigits = String(
    rowOffset + (tRow === null ? result.rows.length : ncols),
  ).length;
  const markerWidth = Math.max(
    32,
    Math.ceil(markerDigits * Math.round((font.size * 11) / 13) * 0.62) + 16,
  );

  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: Ctrl+F is a shortcut for the Find button.
    <div
      className="result-pane"
      onKeyDown={(e) => {
        if (!pressed(e, "common.findResults", source?.conn.kind)) return;
        e.preventDefault();
        setFind((f) => ({
          query: f?.query ?? "",
          at: f?.at ?? 0,
          tick: (f?.tick ?? 0) + 1,
        }));
      }}
    >
      <div className="result-bar">
        {find ? (
          // The open find field takes the place of the search button.
          <FindBar
            query={find.query}
            onQuery={(query) => setFind({ ...find, query, at: 0 })}
            matches={matches.length}
            current={current}
            onStep={(by) =>
              setFind({
                ...find,
                at: stepIndex(current, by, matches.length),
              })
            }
            onClose={closeFind}
            placeholder={t("results.findRows")}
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
        )}
        <button
          type="button"
          className="btn compact ghost toggle"
          aria-pressed={valueOpen}
          title={t("results.valueTitle")}
          onClick={() => setValueOpen(!valueOpen)}
        >
          {t("results.value")}
        </button>
        <button
          type="button"
          className="btn compact ghost toggle"
          aria-pressed={tRow !== null}
          disabled={!canTranspose}
          title={t("results.transposeTitle")}
          onClick={toggleTranspose}
        >
          {t("results.transpose")}
        </button>
        <span className="spacer" />
        {source && <ExportButton source={source} />}
        {status}
      </div>
      <div className="result-body">
        <div className="grid-wrap" ref={wrap} onWheel={wheelPage}>
          <DataEditor
            ref={grid}
            columns={tRow === null ? columns : tColumns}
            rows={tRow === null ? result.rows.length : ncols}
            getCellContent={getCellContent}
            getCellsForSelection
            gridSelection={selection}
            onGridSelectionChange={setSelection}
            onCellEdited={edit ? onCellEdited : undefined}
            onCellActivated={(item) => {
              const [col, row] = dataOf(item);
              const v = result.rows[row]?.[col];
              if (opens?.test(v)) opens.open(v);
              else if (worthPanel(v) && !editableAt(col, row))
                setValueOpen(true);
            }}
            onDelete={edit ? onDelete : undefined}
            provideEditor={edit ? provideEditor : undefined}
            onCellContextMenu={(item, e) => {
              e.preventDefault();
              const [c, r] = item;
              let sel = selection;
              // Right-clicking outside the selection selects that cell first, like a spreadsheet.
              if (!contains(sel, c, r)) {
                sel = cellSelection(c, r);
                setSelection(sel);
              }
              const x = e.bounds.x + e.localEventX;
              const y = e.bounds.y + e.localEventY;
              if (tRow !== null) {
                openMenu(x, y, {
                  row: tRow,
                  col: r,
                  rows: [tRow],
                  cols: [r],
                  range: false,
                });
                return;
              }
              const { rows, cols } = selected(sel);
              openMenu(x, y, {
                row: r,
                col: c,
                rows: rows.includes(r) ? rows : [r],
                cols: cols.includes(c) ? cols : [c],
                range: sel.rows.length === 0 && sel.columns.length === 0,
              });
            }}
            onHeaderContextMenu={(col, e) => {
              e.preventDefault();
              if (tRow !== null) return;
              const cols = selection.columns.hasIndex(col)
                ? selection.columns.toArray()
                : [col];
              openMenu(e.bounds.x + e.localEventX, e.bounds.y + e.localEventY, {
                row: -1,
                col,
                rows: [],
                cols,
                range: false,
              });
            }}
            onColumnResize={(_col, size, index) =>
              tRow === null
                ? setWidths((w) => ({ ...w, [index]: size }))
                : setTWidths((w) => (index === 0 ? [size, w[1]] : [w[0], size]))
            }
            theme={theme}
            drawCell={drawCell}
            drawHeader={drawHeader}
            rowMarkers={{
              kind: "number",
              startIndex: rowOffset + 1,
              width: markerWidth,
            }}
            smoothScrollX
            smoothScrollY
            rowHeight={Math.round(font.size * 2)}
            headerHeight={Math.round((font.size * 28) / 13)}
            width="100%"
            height="100%"
          />
        </div>
        {valueOpen && (
          <ValuePanel
            column={shown && result.columns[shown[0]]}
            value={shown && valueAt(shown[0], shown[1]).v}
            binary={!!shown && result.sources?.[shown[0]]?.kind === "binary"}
            font={font}
            width={valueWidth}
            onResize={setValueWidth}
            onClose={() => setValueOpen(false)}
          />
        )}
      </div>
      {menuAt && (
        <ContextMenu
          x={menuAt.x}
          y={menuAt.y}
          items={menuAt.items}
          onClose={closeMenu}
        />
      )}
    </div>
  );
}
