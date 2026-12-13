/**
 * The columns (or rows) from where a drag started to where the pointer is now, as the
 * `[start, end)` slice a Glide selection takes. The pointer may be past either end of the grid
 * (out of bounds, over the row-number column); it counts as the nearest real index.
 */
export const dragSlice = (
  from: number,
  to: number,
  count: number,
): [number, number] => {
  const last = Math.max(0, count - 1);
  const a = Math.min(Math.max(from, 0), last);
  const b = Math.min(Math.max(to, 0), last);
  return [Math.min(a, b), Math.max(a, b) + 1];
};
