// The Help screen's tabs and manual search. Pure, so it runs under `pnpm test`; manual.ts feeds
// it the bundled pages (which only Vite can load).

/** The Help screen's top tabs, in order; Previous/Next reads the manual through them in this order. */
export const HELP_TABS = [
  "start",
  "mysql",
  "postgres",
  "sqlite",
  "mongodb",
  "redis",
  "ai",
  "reference",
] as const;
export type HelpTab = (typeof HELP_TABS)[number];

// A page not listed here (a new file) lands in Reference.
const PAGE_TABS: Record<string, HelpTab> = {
  "01-start.md": "start",
  "02-layout.md": "start",
  "03-query.md": "start",
  "04-results.md": "start",
  "05-redis.md": "redis",
  "06-mysql-tools.md": "mysql",
  "07-mongodb-tools.md": "mongodb",
  "08-redis-tools.md": "redis",
  "09-ai.md": "ai",
  "12-sqlite.md": "sqlite",
  "13-postgres.md": "postgres",
};

export const tabOf = (pageId: string): HelpTab =>
  PAGE_TABS[pageId] ?? "reference";

/** The pages tab by tab, each tab's pages in their given order. */
export const inTabOrder = <P extends { id: string }>(pages: P[]): P[] =>
  [...pages].sort(
    (a, b) => HELP_TABS.indexOf(tabOf(a.id)) - HELP_TABS.indexOf(tabOf(b.id)),
  );

/** A searchable piece of the manual: a `#`, `##` or `###` heading and the text under it. */
export interface Section {
  page: string;
  tab: HelpTab;
  /** The heading's id in the rendered page; null for the page title, which opens the page at its top. */
  anchor: string | null;
  title: string;
  /** The headings above it: the page title, and for a `###` its `##`. */
  path: string[];
  text: string;
}

// marked writes `<hN id="slug">`; reading the ids back from its output keeps search targets
// identical to the ids the page is rendered with, duplicates (`옵션-1`) included.
const HEADING = /<h([1-3]) id="([^"]*)">([\s\S]*?)<\/h\1>/g;

const ENTITIES: Record<string, string> = {
  amp: "&",
  lt: "<",
  gt: ">",
  quot: '"',
  nbsp: " ",
};

/** Rendered HTML as one line of plain text. */
const plain = (html: string) =>
  html
    .replace(/<br\s*\/?>/gi, " ")
    .replace(/<[^>]*>/g, "")
    .replace(/&(?:#(\d+)|#x([\da-f]+)|(\w+));/gi, (m, dec, hex, name) =>
      dec
        ? String.fromCodePoint(Number(dec))
        : hex
          ? String.fromCodePoint(Number.parseInt(hex, 16))
          : (ENTITIES[name.toLowerCase()] ?? m),
    )
    .replace(/\s+/g, " ")
    .trim();

/** A rendered page split at its headings; anything above the first heading is dropped. */
export function sectionsOf(page: string, html: string): Section[] {
  const tab = tabOf(page);
  const sections: Section[] = [];
  let h1 = "";
  let h2 = "";
  let from = 0;
  for (const m of html.matchAll(HEADING)) {
    const last = sections[sections.length - 1];
    if (last) last.text = plain(html.slice(from, m.index));
    const level = m[1];
    const title = plain(m[3]);
    const path = level === "1" ? [] : level === "2" ? [h1] : [h1, h2];
    if (level === "1") [h1, h2] = [title, ""];
    else if (level === "2") h2 = title;
    sections.push({
      page,
      tab,
      anchor: level === "1" ? null : m[2],
      title,
      path: path.filter(Boolean),
      text: "",
    });
    from = (m.index ?? 0) + m[0].length;
  }
  const last = sections[sections.length - 1];
  if (last) last.text = plain(html.slice(from));
  return sections;
}

const escapeRegExp = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** The words of a query. */
export const termsOf = (query: string) => query.split(/\s+/).filter(Boolean);

/** Splits text so the matched words land at odd indexes (`text.split(re)`). */
export const highlighter = (terms: string[]) =>
  new RegExp(
    // Longest first, so a word that contains another is marked whole.
    `(${[...terms]
      .sort((a, b) => b.length - a.length)
      .map(escapeRegExp)
      .join("|")})`,
    "i",
  );

export const MAX_HITS = 50;
const LEAD = 40;
const SNIPPET = 160;

/** One line of `text` starting a little before the first match (whole words where it can). */
export function snippet(text: string, words: RegExp[]): string {
  let at = -1;
  for (const w of words) {
    const i = text.search(w);
    if (i >= 0 && (at < 0 || i < at)) at = i;
  }
  let start = Math.max(0, at - LEAD);
  if (start > 0) {
    const space = text.indexOf(" ", start);
    if (space >= 0 && space < at) start = space + 1;
  }
  const end = start + SNIPPET;
  return `${start > 0 ? "…" : ""}${text.slice(start, end)}${end < text.length ? "…" : ""}`;
}

export interface Hit extends Section {
  snippet: string;
}

/**
 * Sections holding every word of the query (case-insensitive) in the title or text. Titles holding
 * all the words come first, then those holding some; then the manual's order. At most MAX_HITS,
 * kept together by tab, tabs in the order of their best hit.
 */
export function search(index: Section[], query: string): Hit[] {
  const words = termsOf(query).map((w) => new RegExp(escapeRegExp(w), "i"));
  if (words.length === 0) return [];
  const found: { section: Section; rank: number }[] = [];
  for (const section of index) {
    if (!words.every((w) => w.test(section.title) || w.test(section.text)))
      continue;
    const inTitle = words.filter((w) => w.test(section.title)).length;
    found.push({
      section,
      rank: inTitle === words.length ? 2 : inTitle > 0 ? 1 : 0,
    });
  }
  // Array sort is stable, so equal ranks stay in manual order.
  const top = found.sort((a, b) => b.rank - a.rank).slice(0, MAX_HITS);
  const tabs = [...new Set(top.map((f) => f.section.tab))];
  return tabs.flatMap((tab) =>
    top
      .filter((f) => f.section.tab === tab)
      .map((f) => ({ ...f.section, snippet: snippet(f.section.text, words) })),
  );
}
