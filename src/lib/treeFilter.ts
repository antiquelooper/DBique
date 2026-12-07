import type { ObjectNode, Tree } from "./types";

/**
 * The sidebar's name filter. Rows are named by the connection tree's toggle keys: `f:<folder>`,
 * `c:<connection>`, `o:<connection>\0<db>[\0<table>]`. Object lists are those already loaded,
 * keyed by `listKey`; a database never expanded is not searched.
 */
export interface TreeFilter {
  /** Case-insensitive, the text in one capture group: `name.split(re)` puts the hits at odd indexes. */
  re: RegExp;
  /** The rows that match and the rows above them. */
  shown: ReadonlySet<string>;
  /** The rows above a match: open while the filter is on. */
  through: ReadonlySet<string>;
}

/** The key a loaded object list is kept under: `[]` lists a connection's databases. */
export const listKey = (connId: string, path: string[]) =>
  [connId, ...path].join("\0");

/** A matcher for `text`, or null when there is nothing to match. */
export function matcher(text: string): RegExp | null {
  const q = text.trim();
  return q
    ? new RegExp(`(${q.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")})`, "giu")
    : null;
}

export function filterTree(
  tree: Tree,
  lists: ReadonlyMap<string, ObjectNode[]>,
  re: RegExp,
): TreeFilter {
  const shown = new Set<string>();
  const through = new Set<string>();
  // `search` ignores the global flag's lastIndex, so one regex serves every name.
  const hit = (name: string) => name.search(re) >= 0;
  const parent = new Map(tree.folders.map((f) => [f.id, f.parentId]));
  // Folders above an already shown row are done, and that also ends a (corrupt) cycle.
  const up = (folderId: string | null) => {
    for (
      let id = folderId;
      id !== null && !through.has(`f:${id}`);
      id = parent.get(id) ?? null
    ) {
      shown.add(`f:${id}`);
      through.add(`f:${id}`);
    }
  };
  for (const f of tree.folders) {
    if (!hit(f.name)) continue;
    shown.add(`f:${f.id}`);
    up(f.parentId);
  }
  for (const c of tree.connections) {
    let below = false;
    for (const db of lists.get(listKey(c.id, [])) ?? []) {
      const dbKey = `o:${c.id}\0${db.path.join("\0")}`;
      let inside = false;
      for (const o of lists.get(listKey(c.id, db.path)) ?? []) {
        if (!hit(o.name)) continue;
        shown.add(`o:${c.id}\0${o.path.join("\0")}`);
        inside = true;
      }
      if (inside) through.add(dbKey);
      if (inside || hit(db.name)) {
        shown.add(dbKey);
        below = true;
      }
    }
    if (below) through.add(`c:${c.id}`);
    if (below || hit(c.name)) {
      shown.add(`c:${c.id}`);
      up(c.folderId);
    }
  }
  return { re, shown, through };
}
