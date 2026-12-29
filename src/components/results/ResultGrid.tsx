import {
  AllCellRenderers,
  CompactSelection,
  DataEditorCore,
  type DataEditorProps,
  type DataEditorRef,
  type EditableGridCell,
  type GridCell,
  GridCellKind,
  type GridColumn,
  type GridMouseEventArgs,
  type GridSelection,
  getMiddleCenterBias,
  ImageWindowLoaderImpl,
  InnerGridCellKind,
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
  type MouseEvent,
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
  addRow,
  type EditTarget,
  type Pending,
  REVERT,
  removeAdded,
  setAdded,
  setCell,
  toggleDeleted,
} from "../../lib/editing";
import { familyList, type PanelFont } from "../../lib/fonts";
import { dragSlice } from "../../lib/gridDrag";
import {
  gridRow,
  moveSelection,
  resultRow,
  splitRows,
} from "../../lib/gridRows";
import { useT } from "../../lib/i18n";
import { pressed, tip, useKeymap } from "../../lib/keymap";
import { useDark } from "../../lib/theme";
import type { QueryResult } from "../../lib/types";
import { wheelTurnsPage } from "../../lib/wheelPage";
import { ContextMenu, type MenuEntry } from "../ContextMenu";
import { Icon } from "../Icon";
import { useStored } from "../Splitter";
import { cellText, findCells, perCell, storedText } from "./gridText";
import { ImeEntry, type ImeEntryRef, savingMove } from "./ImeEntry";
import {
  ExportButton,
  type ExportSource,
  FindBar,
  stepIndex,
} from "./ResultTools";
import { jsonObject, VALUE_PANEL, ValuePanel } from "./ValuePanel";

/**
 * Where a grid menu opened: `row` is -1 on a column header; `rows`/`cols` are the selection. Rows
 * are the result's: new rows have a menu of their own (`GridEdit.newRowMenu`).
 */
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

/** Selected grid rows and columns: whole rows/columns first, else the current range. */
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

/** Glide grabs a column's edge for resizing within this many px; a header press that close is not a selection drag. */
const RESIZE_EDGE = 6;

/** Long values (binary hex, big documents) are cut for drawing; copy, Ctrl+C and the overlay keep the full text. */
const MAX_DISPLAY = 500;
const cut = (text: string) =>
  text.length > MAX_DISPLAY ? `${text.slice(0, MAX_DISPLAY)}…` : text;

// No cell shows an image, but the core editor asks for a loader.
const IMAGES = new ImageWindowLoaderImpl();

// The corner selects every row on a click, like a spreadsheet's; Glide's checkbox there only
// shows on hover and reads as a stray control, so it is not drawn.
const drawHeader: DataEditorProps["drawHeader"] = (args, draw) => {
  const c = args.column;
  if (!("rowMarker" in c) || c.rowMarker === undefined) draw();
};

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
      const move = savingMove(e);
      if (!move) return;
      e.preventDefault();
      onFinishedEditing({ ...value, data: e.currentTarget.value }, move);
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
  /** Right-click items for new rows, by their numbers from the top. */
  newRowMenu: (fresh: number[], cols: number[]) => MenuEntry[];
  /** An edit the engine refused (e.g. text that is not a number for a number field). */
  onReject: (message: string) => void;
  /** The user tried to edit a column that cannot be edited: `message` says why. */
  onBlocked: (message: string) => void;
}

/** A column's "not editable" reason is not repeated for the same cell within this time. */
const BLOCKED_MS = 4000;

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
 * The toolbar above the grid has Find, the value panel and Export.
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
  const opensTest = opens?.test;
  const grid = useRef<DataEditorRef>(null);
  const target = edit?.target;
  const pending = edit?.pending;
  const insert = target?.insert;
  /** New rows, above the result's: a row the grid reports goes through `resultRow` first. */
  const added = pending?.added.length ?? 0;
  // Kept with the number of new rows it was made over, so it stays on its rows when that changes.
  const [held, setHeld] = useState({ selection: NO_SELECTION, added: 0 });
  const selection = useMemo(
    () => moveSelection(held.selection, held.added, added, NO_SELECTION),
    [held, added],
  );
  const setSelection = (selection: GridSelection) =>
    setHeld({ selection, added });
  const [menuAt, setMenuAt] = useState<{
    x: number;
    y: number;
    items: MenuEntry[];
  } | null>(null);
  const closeMenu = useCallback(() => setMenuAt(null), []);
  const openMenu = (x: number, y: number, items: MenuEntry[] = []) => {
    if (items.length > 0) setMenuAt({ x, y, items });
  };
  /** `r` is a grid row. */
  const openCellMenu = (c: number, r: number, x: number, y: number) => {
    let sel = selection;
    // Right-clicking outside the selection selects that cell first, like a spreadsheet.
    if (!contains(sel, c, r)) {
      sel = cellSelection(c, r);
      setSelection(sel);
    }
    const picked = selected(sel);
    const { fresh, rows } = splitRows(
      picked.rows.includes(r) ? picked.rows : [r],
      added,
    );
    const cols = picked.cols.includes(c) ? picked.cols : [c];
    const row = resultRow(r, added);
    openMenu(
      x,
      y,
      row === null
        ? edit?.newRowMenu(fresh, cols)
        : menu?.({
            row,
            col: c,
            rows,
            cols,
            range: sel.rows.length === 0 && sel.columns.length === 0,
          }),
    );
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
      added: solidColor(css, "--ok-soft"),
      ok: v("--ok"),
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

  // Dragging over column headers selects the columns between; `from` is where the press began.
  // Glide selects only the pressed header, and selects rows by dragging down the row numbers itself.
  const headerAt = useRef(-1);
  const dragFrom = useRef<number | null>(null);
  const onHover = (args: GridMouseEventArgs) => {
    if (args.buttons === 0) {
      dragFrom.current = null;
      headerAt.current = args.kind === "header" ? args.location[0] : -1;
    } else if (dragFrom.current !== null) {
      // Over the row numbers, below the header or past an edge the pointer still counts as its
      // nearest column; at a horizontal edge Glide scrolls and reports the edge column again.
      setSelection({
        rows: CompactSelection.empty(),
        columns: CompactSelection.fromSingleSelection(
          dragSlice(dragFrom.current, args.location[0], ncols),
        ),
      });
    }
  };
  const startDrag = (e: MouseEvent<HTMLDivElement>) => {
    dragFrom.current = null;
    const col = headerAt.current;
    const b = col >= 0 ? grid.current?.getBounds(col, -1) : undefined;
    // Modified clicks keep Glide's add/extend meaning. The header's edge strips (Glide's resize
    // handle is 5px) are left to Glide, as is any press that is not on the header just hovered.
    if (!b || e.button !== 0 || e.shiftKey || e.ctrlKey || e.metaKey) return;
    const inside =
      e.clientY >= b.y &&
      e.clientY < b.y + b.height &&
      e.clientX - b.x > RESIZE_EDGE &&
      b.x + b.width - e.clientX > RESIZE_EDGE;
    if (!inside) return;
    dragFrom.current = col;
    window.addEventListener(
      "mouseup",
      () => {
        dragFrom.current = null;
      },
      { once: true },
    );
  };

  // What painting and Find read of the stored cells, made once per result.
  const cells = useMemo(() => {
    const ncols = result.columns.length;
    const text = perCell(ncols, (col, row) =>
      storedText(result.rows[row]?.[col]),
    );
    return {
      text,
      lower: perCell(ncols, (col, row) => text(col, row).toLowerCase()),
      panel: perCell(ncols, (col, row) => worthPanel(result.rows[row]?.[col])),
    };
  }, [result]);

  // From here on `row` is a result row and `at` a grid row.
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
  // Only the changed cells' texts follow the pending changes; the stored ones are kept per result.
  const editedTexts = useMemo(() => {
    const texts = new Map<number, string>();
    for (const row of pending?.cells.keys() ?? []) {
      for (let col = 0; col < ncols; col++) {
        if (valueAt(col, row).changed)
          texts.set(row * ncols + col, textAt(col, row).toLowerCase());
      }
    }
    return texts;
  }, [pending, ncols, valueAt, textAt]);
  const matches = useMemo(
    () =>
      findCells(result.rows.length, ncols, cells.lower, editedTexts, needle),
    [needle, result, ncols, cells, editedTexts],
  );
  const matchSet = useMemo(() => new Set(matches), [matches]);
  const current = Math.min(find?.at ?? 0, Math.max(0, matches.length - 1));
  const currentKey = find && matches.length > 0 ? matches[current] : undefined;
  // Stepping to a match scrolls to it and selects it, so the value panel follows.
  // biome-ignore lint/correctness/useExhaustiveDependencies: only a different current match moves the view.
  useEffect(() => {
    if (currentKey === undefined) return;
    const [col, row] = [currentKey % ncols, Math.floor(currentKey / ncols)];
    grid.current?.scrollTo(col, gridRow(row, added));
    setSelection(cellSelection(col, gridRow(row, added)));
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
  const shown = useMemo(() => {
    const [col, at] = selection.current?.cell ?? [ncols, 0];
    if (col >= ncols) return undefined;
    const row = resultRow(at, added);
    if (row !== null) {
      return row < result.rows.length
        ? { col, v: valueAt(col, row).v }
        : undefined;
    }
    // A cell left alone has no value to show, not even NULL.
    const filled = pending?.added[at];
    const key = target?.gridKey(col) ?? "";
    return filled?.has(key) ? { col, v: filled.get(key) } : undefined;
  }, [selection, ncols, added, result, valueAt, pending, target]);

  /** A new row's cell: what was typed, or a hint of what the server puts there. */
  const newCell = useCallback(
    (col: number, at: number): TextCell => {
      const key = target?.gridKey(col) ?? null;
      const filled = pending?.added[at];
      const base = {
        kind: GridCellKind.Text as const,
        allowOverlay: key !== null,
        readonly: key === null,
      };
      if (key === null || !target || !filled?.has(key)) {
        return {
          ...base,
          data: "",
          displayData: cut(insert?.hint(col) ?? ""),
          copyData: "",
        };
      }
      const v = filled.get(key);
      if (v === null) {
        return {
          ...base,
          data: "",
          displayData: "NULL",
          themeOverride: { textDark: theme.textLight },
        };
      }
      const text = target.toText(v);
      return {
        ...base,
        data: text,
        displayData: cut(text),
        copyData: text,
        contentAlign:
          result.sources?.[col]?.kind === "number" ? "right" : "left",
      };
    },
    [target, insert, pending, result, theme],
  );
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
      const text = changed && target ? target.toText(v) : cells.text(col, row);
      return {
        kind: GridCellKind.Text,
        data: text,
        displayData: cut(text),
        // Ctrl+C copies `displayData` unless this is set, which would copy the cut text.
        copyData: text,
        // Long and JSON values open the value panel instead of the viewer (unless something else claims them).
        // Not editable means not changed: `v` is the stored value.
        allowOverlay: editable || (!opensTest?.(v) && !cells.panel(col, row)),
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
      cells,
    ],
  );
  // Changes not yet applied read like a diff: a changed cell shows the stored
  // value struck through in red before the new one, a row to delete is struck through.
  const drawCell = useCallback<NonNullable<DataEditorProps["drawCell"]>>(
    (args, drawContent) => {
      const { ctx, rect, theme: th, col, cell } = args;
      if (cell.kind !== GridCellKind.Text) {
        drawContent();
        return;
      }
      const row = resultRow(args.row, added);
      if (row === null) {
        const key = target?.gridKey(col) ?? "";
        if (pending?.added[args.row]?.has(key)) {
          drawContent();
          return;
        }
        // Drawn here and not by the cell's theme, which its editor would take over.
        const font = `italic ${th.baseFontStyle} ${th.fontFamily}`;
        ctx.save();
        ctx.font = font;
        ctx.textBaseline = "middle";
        ctx.textAlign = "left";
        ctx.fillStyle = insert?.required.includes(key)
          ? marks.danger
          : th.textLight;
        ctx.fillText(
          cell.displayData,
          rect.x + th.cellHorizontalPadding,
          rect.y + rect.height / 2 + getMiddleCenterBias(ctx, font),
        );
        ctx.restore();
        return;
      }
      const deleted = pending?.deleted.has(row) ?? false;
      const changed = !deleted && valueAt(col, row).changed;
      if (!deleted && !changed) {
        drawContent();
        return;
      }
      const font = `${th.baseFontStyle} ${th.fontFamily}`;
      const pad = th.cellHorizontalPadding;
      const right = cell.contentAlign === "right";
      const now = cell.displayData;
      const was = cut(cells.text(col, row));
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
    [pending, valueAt, marks, cells, target, insert, added],
  );
  const getCellContent = useCallback(
    ([c, at]: Item): GridCell => {
      const row = resultRow(at, added);
      return row === null ? newCell(c, at) : dataCell(c, row);
    },
    [newCell, dataCell, added],
  );
  const rowTheme = useCallback(
    (at: number) =>
      resultRow(at, added) === null ? { bgCell: marks.added } : undefined,
    [added, marks],
  );
  // A new row has a green + where the others have their number.
  const renderers = useMemo(
    () =>
      AllCellRenderers.map((r): typeof r =>
        r.kind === InnerGridCellKind.Marker
          ? {
              ...r,
              draw: (args, cell) => {
                if (resultRow(args.row, added) !== null) {
                  r.draw(args, cell);
                  return;
                }
                const { ctx, rect, theme: th } = args;
                ctx.font = th.markerFontFull;
                ctx.fillStyle = marks.ok;
                ctx.fillText(
                  "+",
                  rect.x + rect.width / 2,
                  rect.y +
                    rect.height / 2 +
                    getMiddleCenterBias(ctx, th.markerFontFull),
                );
              },
            }
          : r.kind === GridCellKind.Text
            ? {
                ...r,
                // Screen readers hear NULL and a new row's hints too.
                getAccessibilityString: (c) =>
                  c.kind === GridCellKind.Text ? c.data || c.displayData : "",
              }
            : r,
      ),
    [added, marks],
  );

  const addNewRow = (first: number) => {
    if (!edit) return;
    // First: a grid with nothing selected selects a cell of its own as it takes the focus.
    grid.current?.focus();
    edit.onChange(addRow(edit.pending));
    setHeld({ selection: cellSelection(first, 0), added: added + 1 });
    grid.current?.scrollTo(first, 0);
  };

  const onCellEdited = ([col, at]: Item, cell: EditableGridCell) => {
    const key = edit?.target.gridKey(col);
    if (!edit || key == null || cell.kind !== GridCellKind.Text) return;
    const row = resultRow(at, added);
    const original = row === null ? null : result.rows[row]?.[col];
    let next: Pending;
    // An empty editor on a NULL cell means '' (nothing typed equals NULL); only a missing field reverts to empty.
    if (
      row !== null &&
      original !== null &&
      cell.data === (original === undefined ? "" : cellText(original))
    ) {
      // Back to what the server has: no change to apply.
      next = setCell(edit.pending, row, key, REVERT);
    } else {
      try {
        const value = edit.target.fromText(row ?? -1, key, cell.data);
        next =
          row === null
            ? setAdded(edit.pending, at, key, value)
            : setCell(edit.pending, row, key, value);
      } catch (e) {
        edit.onReject(e instanceof Error ? e.message : String(e));
        return;
      }
    }
    edit.onChange(next);
  };

  const ime = useRef<ImeEntryRef>(null);
  const cellNow = edit && selection.current?.cell;
  const typing = cellNow && getCellContent(cellNow);
  const typable = typing?.kind === GridCellKind.Text && !typing.readonly;

  // Double-click, Enter or typing on a cell that cannot be edited says why, once per cell for a while
  // (typing a word is not five notices). A row marked for deletion needs no explanation.
  const blockedAt = useRef({ cell: "", at: 0 });
  const explain = (col: number, at: number) => {
    const row = resultRow(at, added);
    if (!edit || edit.target.gridKey(col) !== null) return;
    if (row !== null && edit.pending.deleted.has(row)) return;
    const why = edit.target.why?.(col);
    const cell = `${col}\0${at}`;
    const now = Date.now();
    if (
      !why ||
      (blockedAt.current.cell === cell &&
        now - blockedAt.current.at < BLOCKED_MS)
    ) {
      return;
    }
    blockedAt.current = { cell, at: now };
    edit.onBlocked(why);
  };

  // Delete marks the selected rows (or the focused cell's row) for deletion instead of clearing
  // cells; new rows are just dropped.
  const onDelete = (sel: GridSelection): boolean => {
    if (!edit) return false;
    let picked = selected(sel).rows;
    const cell = sel.current?.cell;
    if (picked.length === 0 && cell) picked = [cell[1]];
    const { fresh, rows } = splitRows(picked, added);
    edit.onChange(toggleDeleted(removeAdded(edit.pending, fresh), rows));
    return false;
  };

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
    if (!onWheelPage) return;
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
  const markerDigits = String(rowOffset + result.rows.length).length;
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
        {insert && (
          <button
            type="button"
            className="btn compact ghost"
            disabled={insert.missing.length > 0}
            title={
              insert.missing.length > 0
                ? t("edit.missingRequired", {
                    columns: insert.missing.join(", "),
                  })
                : undefined
            }
            onClick={() => addNewRow(insert.first)}
          >
            <Icon name="plus" />
            {t("results.addRow")}
          </button>
        )}
        <span className="spacer" />
        {source && <ExportButton source={source} />}
        {status}
      </div>
      <div className="result-body">
        {/* biome-ignore lint/a11y/noStaticElementInteractions: the menu key on the focused grid. */}
        <div
          className="grid-wrap"
          ref={wrap}
          onWheel={wheelPage}
          onMouseDownCapture={startDrag}
          onFocus={() => ime.current?.take()}
          onKeyDown={(e) => {
            // The grid reports right clicks only, so the menu key and Shift+F10 open the
            // menu at the current cell here.
            if (e.key !== "ContextMenu" && !(e.shiftKey && e.key === "F10"))
              return;
            const cell = selection.current?.cell;
            const b = cell && grid.current?.getBounds(cell[0], cell[1]);
            if (!cell || !b) return;
            e.preventDefault();
            openCellMenu(cell[0], cell[1], b.x + 8, b.y + b.height);
          }}
        >
          <DataEditorCore
            ref={grid}
            renderers={renderers}
            imageWindowLoader={IMAGES}
            columns={columns}
            rows={gridRow(result.rows.length, added)}
            getCellContent={getCellContent}
            getRowThemeOverride={rowTheme}
            getCellsForSelection
            gridSelection={selection}
            onGridSelectionChange={setSelection}
            onCellEdited={edit ? onCellEdited : undefined}
            onItemHovered={onHover}
            onCellActivated={([col, at]) => {
              const row = resultRow(at, added);
              if (row === null) {
                explain(col, at);
                return;
              }
              const v = result.rows[row]?.[col];
              if (opens?.test(v)) opens.open(v);
              else if (cells.panel(col, row) && !editableAt(col, row))
                setValueOpen(true);
              else explain(col, at);
            }}
            onKeyDown={
              edit
                ? (e) => {
                    const cell = selection.current?.cell;
                    const plain = !e.ctrlKey && !e.metaKey && !e.altKey;
                    if (cell && plain && e.key.length === 1) {
                      explain(cell[0], cell[1]);
                    }
                  }
                : undefined
            }
            onDelete={edit ? onDelete : undefined}
            provideEditor={edit ? provideEditor : undefined}
            onCellContextMenu={(item, e) => {
              e.preventDefault();
              openCellMenu(
                item[0],
                item[1],
                e.bounds.x + e.localEventX,
                e.bounds.y + e.localEventY,
              );
            }}
            onHeaderContextMenu={(col, e) => {
              e.preventDefault();
              const cols = selection.columns.hasIndex(col)
                ? selection.columns.toArray()
                : [col];
              openMenu(
                e.bounds.x + e.localEventX,
                e.bounds.y + e.localEventY,
                menu?.({ row: -1, col, rows: [], cols, range: false }),
              );
            }}
            onColumnResize={(_col, size, index) =>
              setWidths((w) => ({ ...w, [index]: size }))
            }
            theme={theme}
            drawCell={drawCell}
            drawHeader={drawHeader}
            rowMarkers={{
              // Clickable numbers select the row (and dragging down them the rows between).
              kind: "clickable-number",
              startIndex: gridRow(rowOffset + 1, -added),
              width: markerWidth,
            }}
            smoothScrollX
            smoothScrollY
            rowHeight={Math.round(font.size * 2)}
            headerHeight={Math.round((font.size * 28) / 13)}
            width="100%"
            height="100%"
          />
          {edit && (
            <ImeEntry
              ref={ime}
              grid={grid}
              wrap={wrap}
              cell={typable ? cellNow : undefined}
              label={typable ? result.columns[cellNow?.[0] ?? 0] : undefined}
              style={{
                fontFamily: theme.fontFamily,
                fontSize: theme.editorFontSize,
              }}
              onSave={([col, at], text, [right, down]) => {
                const cell = getCellContent([col, at]);
                if (cell.kind !== GridCellKind.Text) return;
                onCellEdited([col, at], { ...cell, data: text });
                if (right === 0 && down === 0) return;
                const to: Item = [
                  Math.min(Math.max(col + right, 0), ncols - 1),
                  Math.min(at + down, gridRow(result.rows.length, added) - 1),
                ];
                setSelection(cellSelection(...to));
                grid.current?.scrollTo(...to);
              }}
            />
          )}
        </div>
        {valueOpen && (
          <ValuePanel
            column={shown && result.columns[shown.col]}
            value={shown?.v}
            binary={!!shown && result.sources?.[shown.col]?.kind === "binary"}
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
