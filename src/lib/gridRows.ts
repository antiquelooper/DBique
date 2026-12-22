import type { GridSelection } from "@glideapps/glide-data-grid";

// New rows sit above the result's rows in the grid, so a grid row is not a result row. Edits,
// Find, copy and the menus speak of result rows, and an UPDATE or DELETE takes its key from one:
// every step from one numbering to the other is in this file. `added` is the number of new rows;
// a new row's own number is its grid row.

/** The result row at grid row `at`; null when that is a new row. */
export const resultRow = (at: number, added: number): number | null =>
  at < added ? null : at - added;

/** The grid row that shows result row `row`. */
export const gridRow = (row: number, added: number): number => row + added;

/** Selected grid rows, told apart. */
export function splitRows(
  at: readonly number[],
  added: number,
): { fresh: number[]; rows: number[] } {
  const fresh: number[] = [];
  const rows: number[] = [];
  for (const i of at) {
    const row = resultRow(i, added);
    if (row === null) fresh.push(i);
    else rows.push(row);
  }
  return { fresh, rows };
}

/**
 * A selection made over `from` new rows, as it stands over `to` of them: it stays on the same
 * result rows. One that touches a new row is dropped when new rows go, so that a Delete key held
 * down does not run on into the rows below.
 */
export function moveSelection(
  selection: GridSelection,
  from: number,
  to: number,
  none: GridSelection,
): GridSelection {
  if (from === to) return selection;
  const { current, rows } = selection;
  const top = Math.min(
    rows.first() ?? Number.POSITIVE_INFINITY,
    current?.range.y ?? Number.POSITIVE_INFINITY,
  );
  if (to < from && top < from) return none;
  const by = to - from;
  return {
    ...selection,
    rows: rows.offset(by),
    current: current && {
      cell: [current.cell[0], current.cell[1] + by],
      range: { ...current.range, y: current.range.y + by },
      rangeStack: current.rangeStack.map((r) => ({ ...r, y: r.y + by })),
    },
  };
}
