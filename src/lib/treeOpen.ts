/**
 * Opening a database row closes the other database rows of its connection, so expanded lists
 * don't pile up. `open` holds the keys of opened non-folder rows (`o:<connId>\0<path…>`); a
 * database is a one-segment path. Deeper keys stay, so a database opens again as it was left.
 */
export function closeOtherDbs(open: Set<string>, key: string): void {
  const db = /^o:([^\0]*)\0[^\0]+$/.exec(key);
  if (!db) return;
  const prefix = `o:${db[1]}\0`;
  for (const k of open) {
    if (k !== key && k.startsWith(prefix) && !k.includes("\0", prefix.length)) {
      open.delete(k);
    }
  }
}
