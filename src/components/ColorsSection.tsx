import { useMemo } from "react";
import {
  COLOR_TOKENS,
  type ColorToken,
  defaultColors,
  NO_COLORS,
  SCHEMES,
  type Scheme,
  useColors,
} from "../lib/colors";
import { type TextKey, useT } from "../lib/i18n";
import { useDark } from "../lib/theme";
import { IconButton } from "./Icon";

const TOKEN_LABEL: Record<ColorToken, TextKey> = {
  text: "colors.token.text",
  muted: "colors.token.muted",
  faint: "colors.token.faint",
  bg: "colors.token.bg",
  panel: "colors.token.panel",
  hover: "colors.token.hover",
  border: "colors.token.border",
  accent: "colors.token.accent",
  "accent-fill": "colors.token.accentFill",
};

const SCHEME_LABEL: Record<Scheme, TextKey> = {
  light: "settings.themeLight",
  dark: "settings.themeDark",
};

/**
 * Settings > Colors: the palette per theme. Applies live, like Appearance; a color set
 * back to its default is dropped, so it follows later default changes again.
 */
export function ColorsSection() {
  const t = useT();
  const [colors, setColors] = useColors();
  const current: Scheme = useDark() ? "dark" : "light";
  const defaults = useMemo(defaultColors, []);

  const set = (s: Scheme, k: ColorToken, v: string | null) => {
    const { [k]: _, ...rest } = colors[s];
    setColors({
      ...colors,
      [s]: v === null || v === defaults[s][k] ? rest : { ...rest, [k]: v },
    });
  };

  return (
    <div className="settings-form">
      <p className="modal-text muted small">{t("colors.lead")}</p>
      <div className="color-grid">
        <span />
        {SCHEMES.map((s) => (
          <span key={s} className="color-scheme">
            {t(SCHEME_LABEL[s])}
            {s === current && (
              <span className="muted"> {t("colors.current")}</span>
            )}
          </span>
        ))}
        {COLOR_TOKENS.map((k) => (
          <div className="color-row" key={k}>
            <span className="color-name">{t(TOKEN_LABEL[k])}</span>
            {SCHEMES.map((s) => {
              const custom = colors[s][k];
              const value = custom ?? defaults[s][k];
              const label = `${t(TOKEN_LABEL[k])} (${t(SCHEME_LABEL[s])})`;
              return (
                <span key={s} className="color-cell">
                  <input
                    type="color"
                    aria-label={label}
                    value={value}
                    onChange={(e) => set(s, k, e.target.value)}
                  />
                  <code className={custom ? "color-hex" : "color-hex muted"}>
                    {value}
                  </code>
                  {custom && (
                    <IconButton
                      icon="undo"
                      label={t("colors.reset", { name: label })}
                      onClick={() => set(s, k, null)}
                    />
                  )}
                </span>
              );
            })}
          </div>
        ))}
      </div>
      <p className="modal-text muted small">{t("colors.untouched")}</p>
      <div className="settings-actions">
        <button
          type="button"
          className="btn"
          disabled={
            Object.keys(colors.light).length +
              Object.keys(colors.dark).length ===
            0
          }
          onClick={() => setColors(NO_COLORS)}
        >
          {t("colors.resetAll")}
        </button>
      </div>
    </div>
  );
}
