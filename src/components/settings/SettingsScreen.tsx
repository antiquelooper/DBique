import {
  type ComponentType,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import { useT } from "../../lib/i18n";
import { pressed, tip } from "../../lib/keymap";
import { queryWords, wordsRegex } from "../../lib/settingsSearch";
import { Icon, IconButton } from "../Icon";
import { WindowControls } from "../WindowControls";
import { AboutSection } from "./AboutSection";
import { AiSection } from "./AiSection";
import { AppearanceSection } from "./AppearanceSection";
import { KeymapSection } from "./KeymapSection";
import { type Filter, FilterContext, type SectionProps } from "./SettingRow";

/**
 * To add a section: one entry here plus its component, which lays out its settings as
 * `SettingGroup`s of `SettingRow`s so the search finds them. Sections of one group stay together.
 */
const SECTIONS = [
  {
    id: "appearance",
    group: "settings.groupGeneral",
    label: "settings.appearance",
    icon: "font",
    Component: AppearanceSection,
  },
  {
    id: "keyboard",
    group: "settings.groupGeneral",
    label: "settings.keyboard",
    icon: "keyboard",
    Component: KeymapSection,
  },
  {
    id: "ai",
    group: "settings.ai",
    label: "settings.ai",
    icon: "sparkle",
    Component: AiSection,
  },
  {
    id: "about",
    group: "settings.groupApp",
    label: "about.title",
    icon: "info",
    Component: AboutSection,
  },
] as const;

type Section = (typeof SECTIONS)[number];
export type SectionId = Section["id"];

const GROUPS = [...new Set(SECTIONS.map((s) => s.group))];

/**
 * Takes over the app while open: Back, the search and the section list where the sidebar was, the
 * selected section where the workspace was. App keeps the normal layout mounted underneath. A
 * search shows the matching rows of every section instead.
 */
export function SettingsScreen({
  section,
  onSection,
  onClose,
  sidebarWidth,
  update,
}: {
  section: SectionId;
  onSection: (id: SectionId) => void;
  onClose: () => void;
  sidebarWidth: number;
  update: SectionProps["update"];
}) {
  const t = useT();
  const field = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const [modifiedOnly, setModifiedOnly] = useState(false);
  // What a search result asked its section to show first, e.g. one AI provider.
  const [pick, setPick] = useState<string | null>(null);
  // Rows count themselves in, so no second list of settings is kept here.
  const [counts, setCounts] = useState<Partial<Record<SectionId, number>>>({});
  const report = useCallback((id: SectionId) => {
    setCounts((c) => ({ ...c, [id]: (c[id] ?? 0) + 1 }));
    return () => setCounts((c) => ({ ...c, [id]: (c[id] ?? 1) - 1 }));
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // Esc also cancels IME composition, e.g. while typing a font name.
      if (e.key === "Escape" && !e.isComposing) onClose();
      // The find key finds settings here; the hidden workspace has nothing to find.
      else if (pressed(e, "common.findResults")) {
        e.preventDefault();
        field.current?.focus();
        field.current?.select();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const go = (id: SectionId, first: string | null = null) => {
    setQuery("");
    setModifiedOnly(false);
    setPick(first);
    onSection(id);
  };

  const words = queryWords(query);
  const active = words.length > 0 || modifiedOnly;
  const re = wordsRegex(words);
  const filter = (s: Section): Filter => ({
    words,
    re,
    modifiedOnly,
    active,
    report,
    section: s.id,
    sectionLabel: t(s.label),
  });
  const total = Object.values(counts).reduce((a, n) => a + n, 0);
  const current = SECTIONS.find((s) => s.id === section) ?? SECTIONS[0];
  const sectionProps: SectionProps = { update, pick, onPick: go };
  // Sections take the props they need of these; the others ignore them.
  const Current: ComponentType<SectionProps> = current.Component;

  return (
    <>
      <aside className="sidebar settings-nav" style={{ width: sidebarWidth }}>
        <button type="button" className="nav-item" onClick={onClose}>
          <Icon name="back" />
          <span className="spacer">{t("settings.back")}</span>
          <kbd className="settings-kbd">Esc</kbd>
        </button>
        <search className="settings-search">
          <span className="key-search">
            <Icon name="search" />
            <input
              ref={field}
              type="text"
              value={query}
              placeholder={t("settings.search")}
              title={tip(t("settings.search"), "common.findResults")}
              aria-label={t("settings.search")}
              spellCheck={false}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => {
                // Clears first; in an empty field Esc goes on to close Settings.
                if (e.key !== "Escape" || e.nativeEvent.isComposing || !query)
                  return;
                e.stopPropagation();
                setQuery("");
              }}
            />
            {query && (
              <IconButton
                icon="close"
                label={t("settings.clearSearch")}
                onClick={() => {
                  setQuery("");
                  field.current?.focus();
                }}
              />
            )}
          </span>
          <label className="check">
            <input
              type="checkbox"
              checked={modifiedOnly}
              onChange={(e) => setModifiedOnly(e.target.checked)}
            />
            {t("settings.modifiedOnly")}
          </label>
        </search>
        <nav className="settings-list" aria-label={t("settings.sections")}>
          {GROUPS.map((g) => (
            <section key={g} className="settings-nav-group">
              <h2>{t(g)}</h2>
              {SECTIONS.filter((s) => s.group === g).map((s) => {
                const n = counts[s.id] ?? 0;
                return (
                  <button
                    key={s.id}
                    type="button"
                    className={active && n === 0 ? "nav-item dim" : "nav-item"}
                    aria-current={
                      !active && s.id === current.id ? "page" : undefined
                    }
                    onClick={() => go(s.id)}
                  >
                    <Icon name={s.icon} />
                    <span className="spacer">{t(s.label)}</span>
                    {active && n > 0 && (
                      <span className="settings-nav-count">{n}</span>
                    )}
                  </button>
                );
              })}
            </section>
          ))}
        </nav>
      </aside>
      <main className="settings-main">
        <header className="settings-bar" data-tauri-drag-region="deep">
          <WindowControls />
        </header>
        <div className="settings-body">
          <div className="settings-column">
            {active ? (
              <>
                <h1 className="settings-title">{t("settings.results")}</h1>
                {SECTIONS.map((s) => {
                  const Component: ComponentType<SectionProps> = s.Component;
                  return (
                    <FilterContext.Provider key={s.id} value={filter(s)}>
                      <Component {...sectionProps} />
                    </FilterContext.Provider>
                  );
                })}
                {total === 0 && (
                  <p className="settings-empty">{t("settings.noMatch")}</p>
                )}
              </>
            ) : (
              <>
                <h1 className="settings-title">{t(current.label)}</h1>
                <FilterContext.Provider value={filter(current)}>
                  <Current {...sectionProps} />
                </FilterContext.Provider>
              </>
            )}
          </div>
        </div>
      </main>
    </>
  );
}
