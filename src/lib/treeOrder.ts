import type { Tree } from "./types";

// Moving folders and connections in the sidebar. Siblings show in the order the
// tree lists them, folders before connections; a move takes an item out and puts it back
// before another item of its kind, or last.

/** A folder or connection being moved; `parentId` is where it is now. */
export interface TreeMove {
  kind: "folder" | "conn";
  id: string;
  parentId: string | null;
}

/** What is under the pointer: a folder or connection row and how far down it (0 to 1), or elsewhere inside a folder (null: the root). */
export type Hit =
  | { kind: "folder" | "conn"; id: string; frac: number }
  | { parentId: string | null };

/** Where a moved item would go. `before`: the sibling it goes in front of, null for last. `mark`: the row to highlight (null: the whole tree). */
export interface Place {
  parentId: string | null;
  before: string | null;
  mark: { id: string; edge: "before" | "after" | "into" } | null;
}

const siblings = (
  tree: Tree,
  kind: TreeMove["kind"],
  parentId: string | null,
): string[] =>
  kind === "folder"
    ? tree.folders.filter((f) => f.parentId === parentId).map((f) => f.id)
    : tree.connections.filter((c) => c.folderId === parentId).map((c) => c.id);

const into = (parentId: string | null): Place => ({
  parentId,
  before: null,
  mark: parentId === null ? null : { id: parentId, edge: "into" },
});

/** Where `item` goes when dropped on `hit`; undefined when it cannot go there or would not move. */
export function placeFor(
  tree: Tree,
  item: TreeMove,
  hit: Hit,
): Place | undefined {
  let place: Place;
  if ("parentId" in hit) {
    // Off the rows (a connection's tables, empty space): into that folder, unless it is already there.
    if (hit.parentId === item.parentId) return undefined;
    place = into(hit.parentId);
  } else if (hit.id === item.id) {
    return undefined;
  } else if (
    hit.kind === "folder" &&
    (item.kind === "conn" || (hit.frac > 0.25 && hit.frac < 0.75))
  ) {
    place = into(hit.id);
  } else if (hit.kind === item.kind) {
    const parentId =
      hit.kind === "folder"
        ? (tree.folders.find((f) => f.id === hit.id)?.parentId ?? null)
        : (tree.connections.find((c) => c.id === hit.id)?.folderId ?? null);
    const after = hit.frac >= 0.5;
    const list = siblings(tree, item.kind, parentId).filter(
      (id) => id !== item.id,
    );
    const before = after ? (list[list.indexOf(hit.id) + 1] ?? null) : hit.id;
    place = {
      parentId,
      before,
      mark: { id: hit.id, edge: after ? "after" : "before" },
    };
  } else {
    // A folder over a connection goes into the connection's folder.
    place = into(
      tree.connections.find((c) => c.id === hit.id)?.folderId ?? null,
    );
  }
  // A folder cannot go into itself or below it; the walk is bounded in case the file has a cycle.
  if (item.kind === "folder") {
    let id = place.parentId;
    for (let n = 0; id && n <= tree.folders.length; n++) {
      if (id === item.id) return undefined;
      id = tree.folders.find((f) => f.id === id)?.parentId ?? null;
    }
  }
  if (place.parentId === item.parentId) {
    const own = siblings(tree, item.kind, item.parentId);
    if (place.before === (own[own.indexOf(item.id) + 1] ?? null)) {
      return undefined;
    }
  }
  return place;
}
