/** What a tree row shows of the tree's shared state; `open`: it renders rows below it. */
export type RowView = Record<string, unknown> & { open: boolean };

/**
 * `memo`'s comparator for a connection tree row that takes the tree's shared state as `ctx` and
 * derives what it shows with `view`: with the same own props and the same view it does not
 * re-render, so a click re-renders the rows it changed instead of every row. The row's handlers
 * keep the `ctx` of its last render, so `view` also covers the state they read. An open row
 * re-renders with every new `ctx`, so the rows below it get that `ctx` and compare their own views.
 */
export function sameRow<P extends { ctx: unknown }>(
  view: (props: P) => RowView,
) {
  return (a: Readonly<P>, b: Readonly<P>) => {
    for (const k in b) if (k !== "ctx" && a[k] !== b[k]) return false;
    if (a.ctx === b.ctx) return true;
    const was = view(a);
    const now = view(b);
    if (now.open) return false;
    for (const k in now) if (was[k] !== now[k]) return false;
    return true;
  };
}
