import type { NameList, RestoreScan } from "../../../lib/types";

const none: NameList = { total: 0, names: [] };

const join = (...lists: NameList[]): NameList => ({
  total: lists.reduce((n, l) => n + l.total, 0),
  names: lists.flatMap((l) => l.names),
});

const prefixed = (verb: string, list: NameList): NameList => ({
  total: list.total,
  names: list.names.map((name) => `${verb} ${name}`),
});

/**
 * What restoring a scanned file does, in the dialog's settings: the same rule as the restore's
 * own (`Effect::leaves_out`). With Ignore on, a table statement naming another database is left
 * out, and into a new database so is one naming the right-clicked database.
 */
export function restorePreview(
  scan: RestoreScan,
  intoNew: boolean,
  ignore: boolean,
) {
  const sameLeft = ignore && intoNew;
  const split = (own: NameList, same: NameList, other: NameList) => ({
    runs: join(own, sameLeft ? none : same, ignore ? none : other),
    left: join(sameLeft ? same : none, ignore ? other : none),
  });
  const dropped = split(scan.dropped, scan.droppedSame, scan.droppedOther);
  const created = split(scan.created, scan.createdSame, scan.createdOther);
  // Writes naming the right-clicked database run when restoring into it, but reach back to it
  // from a new database.
  const reaching = intoNew
    ? join(scan.databaseStatements, scan.sameDatabase)
    : scan.databaseStatements;
  return {
    dropped: dropped.runs,
    created: created.runs,
    // What Ignore leaves out as well as what reaches beyond the target and runs without it, as
    // one list under the heading that says which.
    outside: join(
      reaching,
      prefixed("DROP TABLE", dropped.left),
      prefixed("CREATE TABLE", created.left),
    ),
    // A new database starts empty, so a DROP there loses nothing; one that reaches another
    // database does.
    dangerous: intoNew
      ? !ignore && scan.droppedSame.total + scan.droppedOther.total > 0
      : dropped.runs.total > 0,
  };
}
