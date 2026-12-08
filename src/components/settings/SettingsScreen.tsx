import { type ComponentType, useEffect } from "react";
import { useT } from "../../lib/i18n";
import { Icon } from "../Icon";
import { AboutSection, type SectionProps } from "./AboutSection";
import { AiSection } from "./AiSection";
import { AppearanceSection } from "./AppearanceSection";
import { KeymapSection } from "./KeymapSection";

/** To add a section: one entry here plus its component (which owns or shares its own state). */
const SECTIONS = [
  { id: "ai", label: "settings.ai", icon: "sparkle", Component: AiSection },
  {
    id: "appearance",
    label: "settings.appearance",
    icon: "font",
    Component: AppearanceSection,
  },
  {
    id: "keyboard",
    label: "settings.keyboard",
    icon: "keyboard",
    Component: KeymapSection,
  },
  { id: "about", label: "about.title", icon: "info", Component: AboutSection },
] as const;

export type SectionId = (typeof SECTIONS)[number]["id"];

/**
 * Takes over the app while open: the section list (with Back) where the sidebar was, the selected
 * section where the workspace was. App keeps the normal layout mounted underneath.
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
} & SectionProps) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // Esc also cancels IME composition, e.g. while typing a font name.
      if (e.key === "Escape" && !e.isComposing) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const t = useT();
  const current = SECTIONS.find((s) => s.id === section) ?? SECTIONS[0];
  // Sections take the props they need of these; the others ignore them.
  const Section: ComponentType<SectionProps> = current.Component;
  return (
    <>
      <aside className="sidebar settings-nav" style={{ width: sidebarWidth }}>
        <header className="sidebar-header">
          <button type="button" className="nav-item" onClick={onClose}>
            <Icon name="back" />
            {t("settings.back")}
          </button>
        </header>
        <nav className="settings-list" aria-label={t("settings.sections")}>
          {SECTIONS.map((s) => (
            <button
              key={s.id}
              type="button"
              className="nav-item"
              aria-current={s.id === current.id ? "page" : undefined}
              onClick={() => onSection(s.id)}
            >
              <Icon name={s.icon} />
              {t(s.label)}
            </button>
          ))}
        </nav>
      </aside>
      <main className="settings-main">
        <header className="toolbar">
          <h1 className="toolbar-title">{t(current.label)}</h1>
        </header>
        <div className="settings-body">
          <Section update={update} />
        </div>
      </main>
    </>
  );
}
