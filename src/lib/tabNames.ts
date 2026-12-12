// Tab strip names: a tab shows one name; where it runs (connection, database) is
// added only to tabs whose names would otherwise look the same.

export interface Named {
  id: string;
  /** What the tab is named after, without the number of a second unnamed tab ("Query 2"). */
  name: string;
  conn?: string;
  db?: string;
}

/**
 * For tabs that share a name, the shortest part of where they run that tells them apart: the
 * database, else the connection, else both. When nothing does (two unnamed tabs on the same
 * database), the database. Tabs with a name of their own get nothing.
 */
export function tellApart(tabs: Named[]): Map<string, string> {
  const byName = new Map<string, Named[]>();
  for (const t of tabs) {
    const group = byName.get(t.name);
    if (group) group.push(t);
    else byName.set(t.name, [t]);
  }
  const out = new Map<string, string>();
  for (const group of byName.values()) {
    if (group.length < 2) continue;
    const distinct = (part: (t: Named) => string | undefined) =>
      new Set(group.map(part)).size === group.length;
    const part: (t: Named) => string | undefined =
      distinct((t) => t.db) || !distinct(where)
        ? (t) => t.db
        : distinct((t) => t.conn)
          ? (t) => t.conn
          : where;
    for (const t of group) {
      const text = part(t);
      if (text) out.set(t.id, text);
    }
  }
  return out;
}

/** `connection · database`, or what of it there is. */
export const where = (t: Pick<Named, "conn" | "db">): string =>
  [t.conn, t.db].filter(Boolean).join(" · ");
