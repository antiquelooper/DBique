import type { DataEditorRef, Item } from "@glideapps/glide-data-grid";
import {
  type CSSProperties,
  type KeyboardEvent,
  type RefObject,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";

/** Where the selection goes from a cell whose editor closes with its text saved, as [columns, rows]. */
export type Move = readonly [-1 | 0 | 1, 0 | 1];

/** The move of a key that saves a cell editor, if it is one. Keys of a running IME composition are the IME's. */
export function savingMove(e: KeyboardEvent): Move | null {
  if (e.nativeEvent.isComposing) return null;
  if (e.key === "Enter" && !e.shiftKey) return [0, 1];
  if (e.key === "Tab") return [e.shiftKey ? -1 : 1, 0];
  return null;
}

export interface ImeEntryRef {
  /** Takes the keyboard from the grid, if the selected cell can be edited. */
  take: () => void;
}

/**
 * Lets an IME (Korean, Japanese, ...) start typing into a cell that is only selected. Glide opens its
 * editor on an ASCII key of the canvas, but a browser offers no IME there, and moving the focus once a
 * composition runs breaks its first letter. So this field holds the focus while an editable cell is
 * selected, hands every key on to the grid, and becomes the cell's editor when text arrives in it.
 */
export function ImeEntry({
  ref,
  grid,
  wrap,
  cell,
  label,
  style,
  onSave,
}: {
  ref: RefObject<ImeEntryRef | null>;
  grid: RefObject<DataEditorRef | null>;
  wrap: RefObject<HTMLDivElement | null>;
  /** The selected cell if it can be edited. */
  cell: Item | undefined;
  label: string | undefined;
  /** The grid's font and colors. */
  style: CSSProperties;
  onSave: (cell: Item, text: string, move: Move) => void;
}) {
  const field = useRef<HTMLTextAreaElement>(null);
  // Inside the grid's scroller: it scrolls with its cell, and Glide copies and pastes for a focus in there.
  const [scroller, setScroller] = useState<Element | null>(null);
  const [open, setOpen] = useState<{ cell: Item; at: CSSProperties } | null>(
    null,
  );
  // On every render: Glide makes it only once it has measured its room.
  useEffect(() =>
    setScroller(wrap.current?.querySelector(".dvn-scroller") ?? null),
  );
  const canvas = () => wrap.current?.querySelector("canvas") ?? null;
  const leaving = useRef(false);
  const take = () => {
    // Only from the grid itself: a cell editor or the find field keeps the keyboard.
    if (cell && !leaving.current && canvas()?.contains(document.activeElement))
      field.current?.focus({ preventScroll: true });
  };
  useImperativeHandle(ref, () => ({ take }));

  const [col, row] = cell ?? [];
  // biome-ignore lint/correctness/useExhaustiveDependencies: the focus changes hands only with the cell.
  useEffect(() => {
    const el = field.current;
    if (!el) return;
    if (col === undefined) {
      if (document.activeElement === el) grid.current?.focus();
      return;
    }
    // Screen readers read the cell as they do when the grid has the focus. (+1: the row numbers.)
    el.ariaActiveDescendantElement =
      wrap.current?.querySelector(`#glide-cell-${col + 1}-${row}`) ?? null;
    take();
  }, [scroller, col, row]);

  const start = () => {
    const b = cell && grid.current?.getBounds(cell[0], cell[1]);
    if (open || !b || !scroller) return;
    const s = scroller.getBoundingClientRect();
    setOpen({
      cell,
      at: {
        left: b.x - s.x + scroller.scrollLeft,
        top: b.y - s.y + scroller.scrollTop,
        minWidth: b.width,
        minHeight: b.height,
      },
    });
  };
  const close = (move?: Move) => {
    const text = field.current?.value ?? "";
    if (field.current) field.current.value = "";
    setOpen(null);
    if (open && move) onSave(open.cell, text, move);
  };
  // Glide paints the selection by whether its canvas has the focus.
  const tellGrid = (type: "focusin" | "focusout") =>
    canvas()?.dispatchEvent(new FocusEvent(type, { bubbles: true }));

  return (
    scroller &&
    createPortal(
      <textarea
        ref={field}
        className={open ? "ime-entry open" : "ime-entry"}
        style={{ ...style, ...open?.at }}
        rows={1}
        tabIndex={-1}
        spellCheck={false}
        aria-label={label}
        onFocus={(e) => {
          e.stopPropagation();
          tellGrid("focusin");
        }}
        onBlur={(e) => {
          // Another window came to the front: the field is still the focused one in this one.
          if (document.activeElement === e.currentTarget) return;
          close([0, 0]);
          tellGrid("focusout");
        }}
        onCompositionStart={start}
        onInput={(e) => {
          if (open || e.nativeEvent.isComposing) return;
          // Text without a composition, such as from the emoji panel. The grid does its own pasting.
          if (e.nativeEvent.inputType === "insertText") start();
          else e.currentTarget.value = "";
        }}
        onKeyDown={(e) => {
          if (open) {
            const move = savingMove(e);
            if (move) close(move);
            else if (e.key === "Escape" && !e.nativeEvent.isComposing) close();
            else return;
            e.preventDefault();
            e.stopPropagation();
            return;
          }
          // The IME's own keys. (229: also the first one, sent before its composition starts.)
          if (e.nativeEvent.isComposing || e.keyCode === 229) return;
          e.stopPropagation();
          const key = new KeyboardEvent("keydown", e.nativeEvent);
          if (canvas()?.dispatchEvent(key) === false) e.preventDefault();
          else if (e.key === "Tab") {
            // Past the last cell: Tab goes on from the canvas, or Shift+Tab would only get back to it.
            leaving.current = true;
            canvas()?.focus({ preventScroll: true });
            leaving.current = false;
          }
        }}
      />,
      scroller,
    )
  );
}
