/** Objects and arrays render as compact JSON. */
export const cellText = (v: unknown) =>
  typeof v === "object" ? JSON.stringify(v) : String(v);

/** A cell's text when nothing changed it: NULL, nothing for a missing field, else `cellText`. */
export const storedText = (v: unknown) =>
  v == null ? (v === null ? "NULL" : "") : cellText(v);

/**
 * `f` of a cell, worked out on first use and kept: the grid repaints the same cells on every
 * scroll and hover, and Find reads them all on every keystroke. Make one per result.
 */
export function perCell<T>(
  ncols: number,
  f: (col: number, row: number) => T,
): (col: number, row: number) => T {
  const kept = new Map<number, T>();
  return (col, row) => {
    const at = row * ncols + col;
    let v = kept.get(at);
    if (v === undefined) {
      v = f(col, row);
      kept.set(at, v);
    }
    return v;
  };
}

/**
 * Find over the grid: the cells (as `row * ncols + col`) whose text holds `needle`. `lower` is a
 * stored cell's lowercased text; `edited` has the lowercased text of each changed cell instead.
 */
export function findCells(
  nrows: number,
  ncols: number,
  lower: (col: number, row: number) => string,
  edited: ReadonlyMap<number, string>,
  needle: string,
): number[] {
  const found: number[] = [];
  if (!needle) return found;
  for (let row = 0; row < nrows; row++) {
    for (let col = 0; col < ncols; col++) {
      const at = row * ncols + col;
      if ((edited.get(at) ?? lower(col, row)).includes(needle)) found.push(at);
    }
  }
  return found;
}
