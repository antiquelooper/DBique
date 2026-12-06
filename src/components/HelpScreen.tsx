import {
  type MouseEvent,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { type TextKey, useLang, useT } from "../lib/i18n";
import { type ManualPage, manual, pageHtml } from "../lib/manual";
import { Icon } from "./Icon";

// Sidebar groups by the page each starts at; a page joins the group above it, so a new page
// file needs no entry here unless it starts a group.
const GROUP_STARTS: Record<string, TextKey> = {
  "01-start.md": "help.group.basics",
  "03-query.md": "help.group.queries",
  "05-redis.md": "help.group.engines",
  "09-ai.md": "help.group.app",
};

// A heading counts as the one being read once its top passes this far below the scroll top.
const SPY_OFFSET = 80;

interface Heading {
  id: string;
  text: string;
  sub: boolean;
}

/**
 * The user manual (docs/manual), laid out like a docs site: grouped page list where
 * the sidebar was, the page in a reading column, and the page's headings beside it.
 * App keeps the normal layout mounted underneath.
 */
export function HelpScreen({
  page,
  onPage,
  onClose,
  sidebarWidth,
}: {
  /** Page id (file name), optionally with "#heading". */
  page: string;
  onPage: (page: string) => void;
  onClose: () => void;
  sidebarWidth: number;
}) {
  const t = useT();
  const pages = manual(useLang());
  const body = useRef<HTMLDivElement>(null);
  const article = useRef<HTMLElement>(null);
  const headingEls = useRef<HTMLElement[]>([]);
  const [toc, setToc] = useState<Heading[]>([]);
  const [reading, setReading] = useState<string | null>(null);
  const [id, hash] = page.split("#", 2);
  const index = Math.max(
    0,
    pages.findIndex((p) => p.id === id),
  );
  const current: ManualPage | undefined = pages[index];

  const groups: { key: TextKey | null; pages: ManualPage[] }[] = [];
  for (const p of pages) {
    const key = GROUP_STARTS[p.id];
    if (key || groups.length === 0)
      groups.push({ key: key ?? null, pages: [] });
    groups[groups.length - 1].pages.push(p);
  }
  const group = groups.find((g) => current && g.pages.includes(current))?.key;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.isComposing) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  // The last heading scrolled past; at the very bottom the last one, which may never reach the top.
  const spy = useCallback(() => {
    const el = body.current;
    const hs = headingEls.current;
    if (!el || hs.length === 0) return setReading(null);
    if (el.scrollTop + el.clientHeight >= el.scrollHeight - 2)
      return setReading(hs[hs.length - 1].id);
    const line = el.getBoundingClientRect().top + SPY_OFFSET;
    let at = hs[0].id;
    for (const h of hs) {
      if (h.getBoundingClientRect().top > line) break;
      at = h.id;
    }
    setReading(at);
  }, []);

  // The headings marked rendered with ids; read them back so the outline jumps to the same ids.
  useLayoutEffect(() => {
    const hs = current
      ? [
          ...(article.current?.querySelectorAll<HTMLElement>(
            "h2[id], h3[id]",
          ) ?? []),
        ]
      : [];
    headingEls.current = hs;
    setToc(
      hs.map((h) => ({
        id: h.id,
        text: h.textContent ?? "",
        sub: h.tagName === "H3",
      })),
    );
  }, [current]);

  // A new page starts at its top, or at the heading a link pointed to.
  // biome-ignore lint/correctness/useExhaustiveDependencies: scroll when the page or the target heading changes.
  useEffect(() => {
    const el = body.current;
    if (!el) return;
    const target = hash
      ? document.getElementById(decodeURIComponent(hash))
      : null;
    if (target) target.scrollIntoView({ block: "start" });
    else el.scrollTop = 0;
    // Setting the same scrollTop fires no scroll event, so the outline would keep the old page's mark.
    spy();
  }, [current?.id, hash]);

  // Page links stay in the app; marked rendered them with data-internal.
  const follow = (e: MouseEvent) => {
    const a = (e.target as Element).closest("a[data-internal]");
    if (!a || !current) return;
    e.preventDefault();
    const href = a.getAttribute("href") ?? "";
    onPage(href.startsWith("#") ? `${current.id}${href}` : href);
  };

  const prev = index > 0 ? pages[index - 1] : undefined;
  const next = pages[index + 1];

  return (
    <>
      <aside className="sidebar settings-nav" style={{ width: sidebarWidth }}>
        <header className="sidebar-header">
          <button type="button" className="nav-item" onClick={onClose}>
            <Icon name="back" />
            {t("help.back")}
          </button>
        </header>
        <nav className="settings-list help-nav" aria-label={t("help.pages")}>
          {groups.map((g) => (
            <section key={g.pages[0].id} className="help-group">
              {g.key && <h2 className="help-group-title">{t(g.key)}</h2>}
              {g.pages.map((p) => (
                <button
                  key={p.id}
                  type="button"
                  className="nav-item"
                  aria-current={p === current ? "page" : undefined}
                  onClick={() => onPage(p.id)}
                >
                  {p.title}
                </button>
              ))}
            </section>
          ))}
        </nav>
      </aside>
      <main className="settings-main help-main">
        <header className="toolbar">
          <p className="help-crumbs">
            <span>{group ? t(group) : t("help.title")}</span>
            <span aria-hidden="true">/</span>
            <span>{current?.title}</span>
          </p>
        </header>
        <div ref={body} className="settings-body help-body" onScroll={spy}>
          {current ? (
            <div className="help-page">
              <div className="help-content">
                {/* biome-ignore lint/a11y/useKeyWithClickEvents: clicks come from the links inside, which are focusable and fire click on Enter. */}
                <article
                  ref={article}
                  className="manual"
                  onClick={follow}
                  // biome-ignore lint/security/noDangerouslySetInnerHtml: the manual is bundled from docs/manual at build time, not user or server input.
                  dangerouslySetInnerHTML={{ __html: pageHtml(current) }}
                />
                {(prev || next) && (
                  <nav className="help-pager" aria-label={t("help.pager")}>
                    {prev && (
                      <button
                        type="button"
                        className="help-pager-link"
                        onClick={() => onPage(prev.id)}
                      >
                        <span className="help-pager-dir">
                          <Icon name="back" />
                          {t("help.prev")}
                        </span>
                        <span className="help-pager-title">{prev.title}</span>
                      </button>
                    )}
                    {next && (
                      <button
                        type="button"
                        className="help-pager-link next"
                        onClick={() => onPage(next.id)}
                      >
                        <span className="help-pager-dir">
                          {t("help.next")}
                          <Icon name="chevron" />
                        </span>
                        <span className="help-pager-title">{next.title}</span>
                      </button>
                    )}
                  </nav>
                )}
              </div>
              {toc.length > 0 && (
                <nav className="help-toc" aria-label={t("help.onThisPage")}>
                  <ul>
                    {toc.map((h) => (
                      <li key={h.id}>
                        <button
                          type="button"
                          className={`help-toc-link${h.sub ? " sub" : ""}`}
                          aria-current={
                            h.id === reading ? "location" : undefined
                          }
                          onClick={() =>
                            document
                              .getElementById(h.id)
                              ?.scrollIntoView({ block: "start" })
                          }
                        >
                          {h.text}
                        </button>
                      </li>
                    ))}
                  </ul>
                </nav>
              )}
            </div>
          ) : (
            <p className="placeholder">{t("help.empty")}</p>
          )}
        </div>
      </main>
    </>
  );
}
