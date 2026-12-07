import { useEffect, useId, useMemo, useState } from "react";
import {
  DEFAULT_FONTS,
  groupFamilies,
  installedFonts,
  isMonospace,
  MAX_SIZE,
  MIN_SIZE,
  PANELS,
  type Panel,
  useFonts,
} from "../../lib/fonts";
import { LANGS, setLang, type TextKey, useLang, useT } from "../../lib/i18n";
import {
  RESTORE_MODES,
  type RestoreMode,
  setRestoreMode,
  useRestoreMode,
} from "../../lib/tabsStore";
import { setTheme, THEME_CHOICES, useThemeChoice } from "../../lib/theme";

const SIZES = Array.from(
  { length: MAX_SIZE - MIN_SIZE + 1 },
  (_, i) => MIN_SIZE + i,
);

const SIZE_LABEL: Record<Panel, TextKey> = {
  ui: "fonts.size.ui",
  sidebar: "fonts.size.sidebar",
  editor: "fonts.size.editor",
  results: "fonts.size.results",
  ai: "fonts.size.ai",
};

const RESTORE_LABEL: Record<RestoreMode, TextKey> = {
  always: "tabs.restoreAlways",
  ask: "tabs.restoreAsk",
  never: "tabs.restoreNever",
};

/** Settings > Appearance. Everything applies live, so there is nothing to save. */
export function AppearanceSection() {
  const listId = useId();
  const [families, setFamilies] = useState<string[]>([]);
  useEffect(() => {
    installedFonts().then(setFamilies);
  }, []);
  // Monospace families first: the editor and the grid line up on them.
  const groups = useMemo(() => groupFamilies(families), [families]);
  const t = useT();
  const lang = useLang();
  const theme = useThemeChoice();
  const restore = useRestoreMode();
  const [fonts, setFonts] = useFonts();
  // Only a font that is installed is judged: a half-typed name would flash the hint.
  const proportional =
    fonts.family.trim() !== "" &&
    families.includes(fonts.family) &&
    !isMonospace(fonts.family);

  return (
    <div className="settings-form">
      <div className="field">
        <span>{t("settings.language")}</span>
        <fieldset className="segmented" aria-label={t("settings.language")}>
          {LANGS.map(([id, label]) => (
            <button
              key={id}
              type="button"
              aria-pressed={lang === id}
              onClick={() => setLang(id)}
            >
              {label}
            </button>
          ))}
        </fieldset>
      </div>
      <p className="hint">{t("settings.languageHint")}</p>

      <div className="field">
        <span>{t("settings.theme")}</span>
        <fieldset className="segmented" aria-label={t("settings.theme")}>
          {THEME_CHOICES.map(([id, label]) => (
            <button
              key={id}
              type="button"
              aria-pressed={theme === id}
              onClick={() => setTheme(id)}
            >
              {t(label)}
            </button>
          ))}
        </fieldset>
      </div>
      <p className="hint">{t("settings.themeHint")}</p>

      <h2 className="settings-heading">{t("tabs.bar")}</h2>
      <div className="field">
        <span>{t("tabs.restore")}</span>
        <fieldset className="segmented" aria-label={t("tabs.restore")}>
          {RESTORE_MODES.map((mode) => (
            <button
              key={mode}
              type="button"
              aria-pressed={restore === mode}
              onClick={() => setRestoreMode(mode)}
            >
              {t(RESTORE_LABEL[mode])}
            </button>
          ))}
        </fieldset>
      </div>
      <p className="hint">{t("tabs.restoreHint")}</p>

      <h2 className="settings-heading">{t("fonts.heading")}</h2>
      <p className="modal-text muted small">{t("fonts.hint")}</p>
      <div className="field">
        <label htmlFor={`${listId}-family`}>{t("fonts.family")}</label>
        <input
          id={`${listId}-family`}
          type="text"
          list={listId}
          autoComplete="off"
          spellCheck={false}
          placeholder={t("fonts.default")}
          value={fonts.family}
          onChange={(e) => setFonts({ ...fonts, family: e.target.value })}
        />
      </div>
      {proportional && <p className="hint">{t("fonts.proportional")}</p>}
      <datalist id={listId}>
        {groups.mono.map((f) => (
          <option key={f} value={f} label={t("fonts.monospace")} />
        ))}
        {groups.other.map((f) => (
          <option key={f} value={f} />
        ))}
      </datalist>
      {PANELS.map((panel) => (
        <div className="field" key={panel}>
          <label htmlFor={`${listId}-${panel}`}>{t(SIZE_LABEL[panel])}</label>
          <div className="field-row">
            <select
              id={`${listId}-${panel}`}
              className="port"
              title={t("fonts.sizeTitle")}
              value={fonts.sizes[panel]}
              onChange={(e) =>
                setFonts({
                  ...fonts,
                  sizes: { ...fonts.sizes, [panel]: Number(e.target.value) },
                })
              }
            >
              {SIZES.map((s) => (
                <option key={s} value={s}>
                  {s}px
                </option>
              ))}
            </select>
          </div>
        </div>
      ))}
      <div className="settings-actions">
        <button
          type="button"
          className="btn"
          onClick={() => setFonts(DEFAULT_FONTS)}
        >
          {t("fonts.reset")}
        </button>
      </div>
    </div>
  );
}
