import {
  Fragment,
  type KeyboardEvent as KeyEvent,
  type MouseEvent,
  use,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useLang, useT } from "../lib/i18n";
import { type Chord, chordOf, formatChord, sameChord } from "../lib/keymap";
import {
  type ManualPage,
  manual,
  manualIndex,
  manualLoaded,
  pageHtml,
} from "../lib/manual";
import {
  HELP_TABS,
  type HelpTab,
  type Hit,
  highlighter,
  search,
  tabOf,
  termsOf,
} from "../lib/manualSearch";
import { EngineIcon, Icon } from "./Icon";
import { WindowControls } from "./WindowControls";

// A heading counts as the one being read once its top passes this far below the scroll top.
const SPY_OFFSET = 80;

const SEARCH_KEY: Chord = {
  ctrl: true,
  alt: false,
  shift: false,
  meta: false,
  key: "K",
};

interface Heading {
  id: string;
  text: string;
  sub: boolean;
}

/** The engine's logo before an engine tab, AI's sparkle before AI. */
function TabIcon({ tab }: { tab: HelpTab }) {
  if (tab === "ai") return <Icon name="sparkle" />;
  if (
    tab === "mysql" ||
    tab === "postgres" ||
    tab === "sqlite" ||
    tab === "mongodb" ||
    tab === "redis"
  ) {
    return (
      // The tab's own text already names the engine.
      <span className="help-tab-logo" aria-hidden="true">
        <EngineIcon kind={tab} />
      </span>
    );
  }
  return null;
}

const jumpTo = (id: string) =>
  document.getElementById(id)?.scrollIntoView({ block: "start" });

/**
 * The user manual (docs/manual), laid out like a docs site: tabs and search along the top, the
 * selected tab's pages where the sidebar was, the page in a reading column, and the page's
 * headings beside it. App keeps the normal layout mounted underneath.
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
  use(manualLoaded);
  const pages = manual(useLang());
  const body = useRef<HTMLDivElement>(null);
  const article = useRef<HTMLElement>(null);
  const headingEls = useRef<HTMLElement[]>([]);
  const [toc, setToc] = useState<Heading[]>([]);
  const [reading, setReading] = useState<string | null>(null);
  const [searching, setSearching] = useState(false);
  // Bumped to land again on the page and heading already shown, which `page` cannot express.
  const [visit, setVisit] = useState(0);
  const [id, hash] = page.split("#", 2);
  const index = Math.max(
    0,
    pages.findIndex((p) => p.id === id),
  );
  const current: ManualPage | undefined = pages[index];
  // The tab follows the page, so a link into another tab's page switches tabs too.
  const tab = current ? tabOf(current.id) : null;

  const go = (target: string) =>
    target === page ? setVisit((v) => v + 1) : onPage(target);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.isComposing) onClose();
      else if (sameChord(chordOf(e), SEARCH_KEY)) {
        e.preventDefault();
        setSearching(true);
      }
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
  // biome-ignore lint/correctness/useExhaustiveDependencies: scroll when the page, the target heading, or a repeat visit changes.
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
  }, [current?.id, hash, visit]);

  // Page links stay in the app; marked rendered them with data-internal.
  const follow = (e: MouseEvent) => {
    const a = (e.target as Element).closest("a[data-internal]");
    if (!a || !current) return;
    e.preventDefault();
    const href = a.getAttribute("href") ?? "";
    go(href.startsWith("#") ? `${current.id}${href}` : href);
  };

  // The sidebar lists `##` sections only; reading an `###` marks the `##` above it.
  let readingSection: string | undefined;
  if (reading) {
    for (const h of toc) {
      if (!h.sub) readingSection = h.id;
      if (h.id === reading) break;
    }
  }

  const prev = index > 0 ? pages[index - 1] : undefined;
  const next = pages[index + 1];

  return (
    <div className="help-screen">
      <header className="help-topbar" data-tauri-drag-region="deep">
        <button type="button" className="help-back" onClick={onClose}>
          <Icon name="back" />
          {t("help.back")}
          <kbd>Esc</kbd>
        </button>
        <span className="help-divider" aria-hidden="true" />
        <nav className="help-tabs" aria-label={t("help.tabs")}>
          {HELP_TABS.map((tb) => (
            <button
              key={tb}
              type="button"
              className="help-tab"
              aria-current={tb === tab ? "page" : undefined}
              onClick={() => {
                const first = pages.find((p) => tabOf(p.id) === tb);
                if (first) go(first.id);
              }}
            >
              <TabIcon tab={tb} />
              {t(`help.tab.${tb}`)}
            </button>
          ))}
        </nav>
        <button
          type="button"
          className="help-search-open"
          onClick={() => setSearching(true)}
        >
          <Icon name="search" />
          <span className="help-search-open-label">{t("help.search")}</span>
          <span className="help-keys">
            {formatChord(SEARCH_KEY)
              .split("+")
              .map((k) => (
                <kbd key={k}>{k}</kbd>
              ))}
          </span>
        </button>
        <WindowControls />
      </header>
      <div className="help-layout">
        <aside className="sidebar help-sidebar" style={{ width: sidebarWidth }}>
          <nav className="help-nav" aria-label={t("help.pages")}>
            {pages
              .filter((p) => tabOf(p.id) === tab)
              .map((p) => (
                <Fragment key={p.id}>
                  <button
                    type="button"
                    className="help-nav-page"
                    aria-current={p === current ? "page" : undefined}
                    onClick={() => go(p.id)}
                  >
                    {p.title}
                  </button>
                  {p === current &&
                    toc
                      .filter((h) => !h.sub)
                      .map((h) => (
                        <button
                          key={h.id}
                          type="button"
                          className="help-nav-section"
                          aria-current={
                            h.id === readingSection ? "location" : undefined
                          }
                          onClick={() => jumpTo(h.id)}
                        >
                          {h.text}
                        </button>
                      ))}
                </Fragment>
              ))}
          </nav>
        </aside>
        <main className="help-main">
          <div ref={body} className="help-body" onScroll={spy}>
            {current ? (
              <div className="help-page">
                <div className="help-content">
                  <p className="help-crumbs">
                    <span>{t(`help.tab.${tabOf(current.id)}`)}</span>
                    <span aria-hidden="true">/</span>
                    <span>{current.title}</span>
                  </p>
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
                          onClick={() => go(prev.id)}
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
                          onClick={() => go(next.id)}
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
                            onClick={() => jumpTo(h.id)}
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
      </div>
      {searching && (
        <SearchPalette
          onGo={(target) => {
            setSearching(false);
            go(target);
          }}
          onClose={() => setSearching(false)}
        />
      )}
    </div>
  );
}

/** The search box over the Help screen: sections of the manual in the current language. */
function SearchPalette({
  onGo,
  onClose,
}: {
  /** A page id, with "#heading" unless the hit is the page's title. */
  onGo: (target: string) => void;
  onClose: () => void;
}) {
  const t = useT();
  const lang = useLang();
  const ref = useRef<HTMLDialogElement>(null);
  const [query, setQuery] = useState("");
  const [at, setAt] = useState(0);
  const hits = useMemo(() => search(manualIndex(lang), query), [lang, query]);
  const terms = termsOf(query);
  const marker = terms.length > 0 ? highlighter(terms) : null;
  const current = Math.min(at, hits.length - 1);

  useEffect(() => {
    // StrictMode runs effects twice; showModal() on an open dialog throws in older WebViews.
    if (ref.current && !ref.current.open) ref.current.showModal();
  }, []);

  const open = (h: Hit) => onGo(h.anchor ? `${h.page}#${h.anchor}` : h.page);

  const marked = (text: string) =>
    marker
      ? text.split(marker).map((part, i) =>
          // biome-ignore lint/suspicious/noArrayIndexKey: the parts of a split never move.
          i % 2 ? <mark key={i}>{part}</mark> : part,
        )
      : text;

  const onKeyDown = (e: KeyEvent) => {
    if (e.key === "Escape") {
      // The dialog closes itself; Help's own Escape must not close Help as well.
      e.stopPropagation();
    } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
      e.preventDefault();
      const h = hits[current];
      if (h) open(h);
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (hits.length === 0) return;
      const step = e.key === "ArrowDown" ? 1 : -1;
      setAt((current + step + hits.length) % hits.length);
    }
  };

  return (
    <dialog
      ref={ref}
      className="help-search"
      aria-label={t("help.search")}
      onClose={onClose}
      onKeyDown={onKeyDown}
      // A press on the backdrop lands on the dialog itself; its contents cover the rest of it.
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) ref.current?.close();
      }}
    >
      <div className="help-search-field">
        <Icon name="search" />
        <input
          type="text"
          aria-label={t("help.search")}
          placeholder={t("help.search")}
          // showModal() focuses it: the first focusable thing in the dialog.
          autoComplete="off"
          spellCheck={false}
          value={query}
          onChange={(e) => {
            setQuery(e.target.value);
            setAt(0);
          }}
        />
      </div>
      {terms.length > 0 && (
        <div
          role="listbox"
          aria-label={t("help.searchResults")}
          className="help-search-results"
        >
          {hits.length === 0 && (
            <p className="help-search-empty">{t("help.noResults")}</p>
          )}
          {hits.map((h, i) => (
            <Fragment key={`${h.page}#${h.anchor}`}>
              {h.tab !== hits[i - 1]?.tab && (
                <div className="help-search-group">
                  <TabIcon tab={h.tab} />
                  {t(`help.tab.${h.tab}`)}
                </div>
              )}
              <button
                type="button"
                role="option"
                aria-selected={i === current}
                // Keeps the highlighted row in view while arrowing through a long list.
                ref={
                  i === current
                    ? (el) => el?.scrollIntoView({ block: "nearest" })
                    : undefined
                }
                className="help-search-hit"
                onMouseMove={() => setAt(i)}
                onClick={() => open(h)}
              >
                {h.path.length > 0 && (
                  <span className="help-search-path">{h.path.join(" › ")}</span>
                )}
                <span className="help-search-title">{marked(h.title)}</span>
                {h.snippet && (
                  <span className="help-search-snippet">
                    {marked(h.snippet)}
                  </span>
                )}
              </button>
            </Fragment>
          ))}
        </div>
      )}
      <footer className="help-search-keys">
        <span>
          <kbd>↑</kbd>
          <kbd>↓</kbd>
          {t("help.searchMove")}
        </span>
        <span>
          <kbd>Enter</kbd>
          {t("help.searchOpen")}
        </span>
        <span>
          <kbd>Esc</kbd>
          {t("common.close")}
        </span>
      </footer>
    </dialog>
  );
}
