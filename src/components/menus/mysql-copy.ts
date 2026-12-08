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

export const toJson = (columns: string[], rows: unknown[][]) =>
  JSON.stringify(
    rows.map((r) => Object.fromEntries(columns.map((c, i) => [c, r[i]]))),
    null,
    2,
  );

export const toMarkdown = (columns: string[], rows: unknown[][]) =>
  [
    `| ${columns.map(mdField).join(" | ")} |`,
    `| ${columns.map(() => "---").join(" | ")} |`,
    ...rows.map((r) => `| ${r.map(mdField).join(" | ")} |`),
  ].join("\n");
