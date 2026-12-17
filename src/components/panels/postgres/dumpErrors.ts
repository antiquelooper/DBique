import type { TextKey } from "../../../lib/i18n";

type Translate = (key: TextKey, params?: Record<string, string>) => string;

/** The texts the backend builds itself for a dump or restore that cannot go on, in its own words,
 * and the key of the localized text for each. What the server says is not in this list. */
const REFUSALS: [RegExp, TextKey, string[]][] = [
  [
    /^"(.*)" is a read-only connection: writes are refused$/s,
    "run.readOnlyRefused",
    ["name"],
  ],
  [/^The file is no longer selected; pick it again$/, "pgdump.fileGone", []],
  [
    /^Schema (.*) does not exist; choose the schemas again$/s,
    "pgdump.schemaGone",
    ["name"],
  ],
  [
    /^Table (.*) does not exist; choose the tables again$/s,
    "sqlitedb.tableGone",
    ["name"],
  ],
  [/^Cannot open (.*): ([^:]*)$/s, "pgdump.cannotOpen", ["path", "reason"]],
  [/^Cannot read (.*): ([^:]*)$/s, "pgdump.cannotRead", ["path", "reason"]],
  [/^Cannot create (.*): ([^:]*)$/s, "pgdump.cannotCreate", ["path", "reason"]],
  [/^Cannot write the file: (.*)$/s, "pgdump.cannotWrite", ["reason"]],
];

/** Lines the backend adds below a failed statement's server error. */
const NOTES: [string, TextKey][] = [
  ["The statement is not valid UTF-8", "pgdump.notUtf8"],
  [
    "The restore stops here: the connection cannot go on after a COPY the server refused to start.",
    "pgdump.copyStops",
  ],
  // SQLite runs a file in one transaction.
  ["Nothing was changed.", "sqlitedb.nothingChanged"],
];

const STOPPED_AT = /^Statement (\d+) failed: (.*)$/s;

/** `message` of a failed PostgreSQL or SQLite dump or restore in the user's language where the app wrote it
 * (a refusal, the statement a restore stopped at, a note under it), and as it came where the
 * server did. A cancel is not here: `cancelledText` has those. */
export function dumpErrorText(message: string, tr: Translate): string {
  const stopped = STOPPED_AT.exec(message);
  if (stopped) {
    const lines = stopped[2]
      .split("\n")
      .map((line) => {
        const note = NOTES.find(([text]) => text === line);
        return note ? tr(note[1]) : line;
      })
      .join("\n");
    return tr("pgdump.stoppedAt", { n: stopped[1], message: lines });
  }
  for (const [pattern, key, names] of REFUSALS) {
    const found = pattern.exec(message);
    if (found) {
      return tr(
        key,
        names.length > 0
          ? Object.fromEntries(names.map((n, i) => [n, found[i + 1]]))
          : undefined,
      );
    }
  }
  return message;
}
