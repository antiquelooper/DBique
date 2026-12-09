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
import {
  DEFAULT_LANG,
  LANGS,
  setLang,
  type TextKey,
  useLang,
  useT,
} from "../../lib/i18n";
import {
  DEFAULT_RESTORE,
  RESTORE_MODES,
  type RestoreMode,
  setRestoreMode,
  useRestoreMode,
} from "../../lib/tabsStore";
import {
  DEFAULT_THEME,
  setTheme,
  THEME_CHOICES,
  useThemeChoice,
} from "../../lib/theme";
import { SettingGroup, SettingRow } from "./SettingRow";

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
  const setSize = (panel: Panel, size: number) =>
    setFonts({ ...fonts, sizes: { ...fonts.sizes, [panel]: size } });
  const setFamily = (family: string) => setFonts({ ...fonts, family });

  return (
    <>
      <SettingGroup label={t("settings.groupGeneral")}>
        <SettingRow
          label={t("settings.language")}
          description={t("settings.languageHint")}
          keywords={LANGS.map(([, name]) => name).join(" ")}
          modified={lang !== DEFAULT_LANG}
          onReset={() => setLang(DEFAULT_LANG)}
        >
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
        </SettingRow>
        <SettingRow
          label={t("settings.theme")}
          description={t("settings.themeHint")}
          keywords={THEME_CHOICES.map(([, label]) => t(label)).join(" ")}
          modified={theme !== DEFAULT_THEME}
          onReset={() => setTheme(DEFAULT_THEME)}
        >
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
        </SettingRow>
        <SettingRow
          label={t("tabs.restore")}
          description={t("tabs.restoreHint")}
          modified={restore !== DEFAULT_RESTORE}
          onReset={() => setRestoreMode(DEFAULT_RESTORE)}
        >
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
        </SettingRow>
      </SettingGroup>

      <SettingGroup
        label={t("fonts.heading")}
        after={
          <div className="settings-after">
            <button
              type="button"
              className="btn"
              onClick={() => setFonts(DEFAULT_FONTS)}
            >
              {t("fonts.reset")}
            </button>
          </div>
        }
      >
        <SettingRow
          label={t("fonts.family")}
          description={t("fonts.hint")}
          modified={fonts.family !== DEFAULT_FONTS.family}
          onReset={() => setFamily(DEFAULT_FONTS.family)}
          note={
            proportional && (
              <p className="settings-row-hint">{t("fonts.proportional")}</p>
            )
          }
        >
          <input
            type="text"
            className="settings-font"
            list={listId}
            autoComplete="off"
            spellCheck={false}
            aria-label={t("fonts.family")}
            placeholder={t("fonts.default")}
            value={fonts.family}
            onChange={(e) => setFamily(e.target.value)}
          />
          <datalist id={listId}>
            {groups.mono.map((f) => (
              <option key={f} value={f} label={t("fonts.monospace")} />
            ))}
            {groups.other.map((f) => (
              <option key={f} value={f} />
            ))}
          </datalist>
        </SettingRow>
        {PANELS.map((panel) => (
          <SettingRow
            key={panel}
            label={t(SIZE_LABEL[panel])}
            modified={fonts.sizes[panel] !== DEFAULT_FONTS.sizes[panel]}
            onReset={() => setSize(panel, DEFAULT_FONTS.sizes[panel])}
          >
            <select
              className="settings-size"
              aria-label={t(SIZE_LABEL[panel])}
              title={t("fonts.sizeTitle")}
              value={fonts.sizes[panel]}
              onChange={(e) => setSize(panel, Number(e.target.value))}
            >
              {SIZES.map((s) => (
                <option key={s} value={s}>
                  {s}px
                </option>
              ))}
            </select>
          </SettingRow>
        ))}
      </SettingGroup>
    </>
  );
}
