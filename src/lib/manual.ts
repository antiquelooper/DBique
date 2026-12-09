import { marked, Renderer } from "marked";
import type { Lang } from "./i18n";
import { inTabOrder, type Section, sectionsOf } from "./manualSearch";

// The user manual is bundled at build time, so Help works offline and the same files read on
// GitHub are what the app shows: docs/manual/*.md is Korean, docs/manual/en/*.md English.
const KO = import.meta.glob("../../docs/manual/*.md", {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;
const EN = import.meta.glob("../../docs/manual/en/*.md", {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;
const IMAGES = import.meta.glob("../../docs/manual/images/*", {
  query: "?url",
  import: "default",
  eager: true,
}) as Record<string, string>;

export interface ManualPage {
  /** File name, e.g. "03-query.md"; links between pages use it. */
  id: string;
  /** The page's first `# ` heading. */
  title: string;
  source: string;
}

const fileName = (path: string) => path.slice(path.lastIndexOf("/") + 1);

const pages = (sources: Record<string, string>): ManualPage[] =>
  Object.entries(sources)
    .map(([path, source]) => ({
      id: fileName(path),
      title: /^# (.+)$/m.exec(source)?.[1].trim() ?? fileName(path),
      source,
    }))
    .sort((a, b) => a.id.localeCompare(b.id));

const MANUALS: Record<Lang, ManualPage[]> = (() => {
  const ko = inTabOrder(pages(KO));
  const en = pages(EN);
  // A page missing in English shows in Korean rather than not at all.
  return {
    ko,
    en: ko.map((p) => en.find((e) => e.id === p.id) ?? p),
  };
})();

/** The manual's pages in the language, tab by tab (file name order within a tab). */
export const manual = (lang: Lang): ManualPage[] => MANUALS[lang];

const imageUrls = new Map(
  Object.entries(IMAGES).map(([path, url]) => [
    `images/${fileName(path)}`,
    url,
  ]),
);

const escapeHtml = (s: string) =>
  s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/** Links to other pages (`03-query.md#…`) or headings (`#…`); the screen handles them. */
export const INTERNAL_LINK = /^(?:[\w-]+\.md)?(?:#.*)?$/;

class ManualRenderer extends Renderer {
  link(href: string | null, title: string | null, text: string): string {
    if (!href) return text;
    if (INTERNAL_LINK.test(href)) {
      const t = title ? ` title="${escapeHtml(title)}"` : "";
      return `<a href="${escapeHtml(href)}" data-internal${t}>${text}</a>`;
    }
    // The frontend may not open URLs (no shell/opener permission): show where it points instead.
    return `<span class="external-link" title="${escapeHtml(href)}">${text}</span>`;
  }

  image(href: string | null, title: string | null, text: string): string {
    const url = href && imageUrls.get(href.replace(/^(?:\.{1,2}\/)+/, ""));
    if (!url) return escapeHtml(text);
    const t = title ? ` title="${escapeHtml(title)}"` : "";
    return `<img src="${escapeHtml(url)}" alt="${escapeHtml(text)}"${t}>`;
  }
}

const renderer = new ManualRenderer();
const rendered = new Map<string, string>();

/** The page as HTML, rendered once per source. */
export function pageHtml(page: ManualPage): string {
  let html = rendered.get(page.source);
  if (html === undefined) {
    html = marked.parse(page.source, { renderer });
    rendered.set(page.source, html);
  }
  return html;
}

const indexes = new Map<Lang, Section[]>();

/** The manual in sections for search, built on the first search in each language. */
export function manualIndex(lang: Lang): Section[] {
  let index = indexes.get(lang);
  if (!index) {
    index = manual(lang).flatMap((p) => sectionsOf(p.id, pageHtml(p)));
    indexes.set(lang, index);
  }
  return index;
}
