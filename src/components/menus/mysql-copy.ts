// Text forms of result rows for the grid's Copy menu. Trivial on purpose: SQL goes through the
// backend (mysqlRowSql), which owns literal escaping.

/** A cell as text; objects and arrays (JSON columns) as compact JSON. */
export const cellText = (v: unknown, nul = "NULL"): string =>
  v === null || v === undefined
    ? nul
    : typeof v === "object"
      ? JSON.stringify(v)
      : String(v);

/** NULL stays `NULL` so it is not mistaken for an empty string; tabs and line breaks would break
 * the grid when pasted into a spreadsheet. */
const tsvField = (v: unknown) => cellText(v).replace(/[\t\r\n]+/g, " ");

/** Same rules as the backend's CSV export: NULL is an empty field, an empty string is `""`. */
const csvField = (v: unknown) => {
  if (v === null || v === undefined) return "";
  const s = cellText(v);
  return s === "" || /[",\r\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
};

const mdField = (v: unknown) =>
  cellText(v).replace(/\|/g, "\\|").replace(/\r?\n/g, "<br>");

/** Tab-separated lines without a header. */
export const tsvRows = (rows: unknown[][]) =>
  rows.map((r) => r.map(tsvField).join("\t")).join("\n");

export const toTsv = (columns: string[], rows: unknown[][]) =>
  tsvRows([columns, ...rows]);

export const toCsv = (columns: string[], rows: unknown[][]) =>
  `${[columns, ...rows].map((r) => r.map(csvField).join(",")).join("\n")}\n`;

/** Column names as object keys: a repeated name (`u.id, o.id`) gets `_2`, `_3`, … so no value is lost. */
export function uniqueNames(columns: string[]): string[] {
  const used = new Set(columns);
  const seen = new Set<string>();
  return columns.map((c) => {
    let name = c;
    // A suffixed name must not take the place of a column that really has that name.
    for (let n = 2; seen.has(name) || (name !== c && used.has(name)); n++) {
      name = `${c}_${n}`;
    }
    seen.add(name);
    return name;
  });
}

export const toJson = (columns: string[], rows: unknown[][]) => {
  const keys = uniqueNames(columns);
  return JSON.stringify(
    rows.map((r) => Object.fromEntries(keys.map((k, i) => [k, r[i]]))),
    null,
    2,
  );
};

export const toMarkdown = (columns: string[], rows: unknown[][]) =>
  [
    `| ${columns.map(mdField).join(" | ")} |`,
    `| ${columns.map(() => "---").join(" | ")} |`,
    ...rows.map((r) => `| ${r.map(mdField).join(" | ")} |`),
  ].join("\n");
