/** Rows `from` up to, not including, `to`. */
export interface RowRange {
  from: number;
  to: number;
}

/**
 * The rows to render of a list of `count` rows, each `rowHeight` high: whole pages of the
 * `viewHeight` high viewport, so scrolling renders once per page, and two pages more above and
 * below: the browser may show a fast scroll a frame before the scroll event renders its rows.
 * `above`: how much of the list is above the viewport (negative: it starts below the viewport's
 * top).
 */
export function visibleRows(
  above: number,
  viewHeight: number,
  rowHeight: number,
  count: number,
): RowRange {
  const page = Math.ceil(viewHeight / rowHeight);
  const clamp = (row: number) => Math.min(Math.max(row, 0), count);
  return {
    from: clamp((Math.floor(above / rowHeight / page) - 2) * page),
    to: clamp((Math.ceil((above + viewHeight) / rowHeight / page) + 2) * page),
  };
}

/** The rows of `range` and the valid ones of `pinned`, each once and in order. */
export function renderedRows(
  { from, to }: RowRange,
  pinned: number[],
  count: number,
): number[] {
  const rows = new Set(pinned.filter((i) => i >= 0 && i < count));
  for (let i = from; i < Math.min(to, count); i++) rows.add(i);
  return [...rows].sort((a, b) => a - b);
}
