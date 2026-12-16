import {
  createContext,
  type ReactNode,
  useContext,
  useLayoutEffect,
} from "react";
import { useT } from "../../lib/i18n";
import { matchesAll } from "../../lib/settingsSearch";
import type { SectionId } from "./SettingsScreen";

/** What SettingsScreen passes every section; each takes the ones it needs. */
export interface SectionProps {
  /** A newer release: found (`available`), being downloaded, or ready to restart into. */
  update: {
    available: string | null;
    downloading: boolean;
    ready: string | null;
    onDownload: (version: string) => void;
    onInstall: (version: string) => void;
  };
  /** What a search result asked the section to show first (AI: a provider). */
  pick: string | null;
  /** Leaves the search for `section`, showing `pick` there first. */
  onPick: (section: SectionId, pick: string) => void;
}

/** The Settings search as rows see it, set by SettingsScreen around each section. */
export interface Filter {
  words: string[];
  /** The words as a highlight (`wordsRegex`). */
  re: RegExp | null;
  modifiedOnly: boolean;
  /** A search or Modified only is on: every section shows only its matching rows. */
  active: boolean;
  section: SectionId;
  sectionLabel: string;
  /** Counts one shown row toward a section; returns the undo. */
  report: (section: SectionId) => () => void;
}

export const FilterContext = createContext<Filter>({
  words: [],
  re: null,
  modifiedOnly: false,
  active: false,
  section: "appearance",
  sectionLabel: "",
  report: () => () => {},
});

export const useFilter = () => useContext(FilterContext);

// The group a row sits in: its name is searched along with the row's own text.
const GroupContext = createContext("");

/** `text` with the search words marked. */
function Marked({ text }: { text: string }) {
  const { re } = useFilter();
  if (!re) return text;
  return text.split(re).map((part, i) =>
    // biome-ignore lint/suspicious/noArrayIndexKey: the parts of a split never move.
    i % 2 ? <mark key={i}>{part}</mark> : part,
  );
}

/**
 * A labelled box of rows. While searching, its heading reads `Section › Group`; a group whose rows
 * all hid is hidden by CSS. `title` replaces the label outside a search; `after` (buttons under the
 * box) shows only outside a search.
 */
export function SettingGroup({
  label,
  title,
  after,
  children,
}: {
  label: string;
  title?: ReactNode;
  after?: ReactNode;
  children: ReactNode;
}) {
  const { active, sectionLabel } = useFilter();
  return (
    <section className="settings-group">
      <h2 className="settings-group-label">
        {active ? (
          <>
            {sectionLabel} › <Marked text={label} />
          </>
        ) : (
          (title ?? label)
        )}
      </h2>
      <div className="settings-box">
        <GroupContext.Provider value={label}>{children}</GroupContext.Provider>
      </div>
      {!active && after}
    </section>
  );
}

/**
 * One setting: label and description on the left, the control on the right. It hides itself when
 * the search does not match it, and counts toward its section when it shows.
 */
export function SettingRow({
  label,
  description,
  keywords,
  modified = false,
  onReset,
  onClick,
  icon,
  detail,
  note,
  children,
}: {
  label: string;
  description?: string;
  /** Searched but not shown, like a shortcut's keys. */
  keywords?: string;
  /** Differs from the default: marked, and kept by Modified only. */
  modified?: boolean;
  /** Offered on hover while `modified`. */
  onReset?: () => void;
  /** Makes the whole row one button. */
  onClick?: () => void;
  icon?: ReactNode;
  /** Under the description, not searched. */
  detail?: ReactNode;
  /** Across the row's full width, under it. */
  note?: ReactNode;
  children?: ReactNode;
}) {
  const t = useT();
  const { words, modifiedOnly, active, section, report } = useFilter();
  const group = useContext(GroupContext);
  const shown =
    !active ||
    ((!modifiedOnly || modified) &&
      matchesAll(words, [group, label, description, keywords]));
  // Layout effect: the counts and the empty state settle before the results paint.
  useLayoutEffect(() => {
    if (active && shown) return report(section);
  }, [active, shown, report, section]);
  if (!shown) return null;

  const className = `settings-row${modified ? " modified" : ""}`;
  const body = (
    <>
      {icon}
      <span className="settings-row-text">
        <span className="settings-row-label">
          <Marked text={label} />
        </span>
        {description && (
          <span className="settings-row-desc">
            <Marked text={description} />
          </span>
        )}
        {detail}
      </span>
      <span className="settings-row-control">
        {modified && onReset && (
          <button type="button" className="settings-reset" onClick={onReset}>
            {t("settings.resetDefault")}
          </button>
        )}
        {children}
      </span>
      {note && <div className="settings-row-note">{note}</div>}
    </>
  );
  return onClick ? (
    <button
      type="button"
      className={`${className} settings-button`}
      onClick={onClick}
    >
      {body}
    </button>
  ) : (
    <div className={className}>{body}</div>
  );
}
