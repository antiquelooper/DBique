import {
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
  useEffect,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { useT } from "../lib/i18n";
import { Icon } from "./Icon";

export interface TabListItem {
  id: string;
  /** Full text, what the filter matches. */
  title: string;
  /** How the tab looks in the strip. */
  body: ReactNode;
}

/** The list button at the end of the tab strip: every tab in a list with a filter box. */
export function TabList({
  items,
  activeId,
  onSelect,
}: {
  items: TabListItem[];
  activeId: string | null;
  onSelect: (id: string) => void;
}) {
  const t = useT();
  const [anchor, setAnchor] = useState<DOMRect | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  return (
    <>
      <button
        ref={button}
        type="button"
        className="icon-btn"
        aria-label={t("tabs.all")}
        title={t("tabs.all")}
        aria-haspopup="listbox"
        aria-expanded={anchor !== null}
        disabled={items.length === 0}
        onClick={(e) =>
          setAnchor(anchor ? null : e.currentTarget.getBoundingClientRect())
        }
      >
        <Icon name="down" />
      </button>
      {anchor && (
        <Popup
          anchor={anchor}
          opener={button}
          items={items}
          activeId={activeId}
          onSelect={(id) => {
            setAnchor(null);
            onSelect(id);
          }}
          onClose={() => setAnchor(null)}
        />
      )}
    </>
  );
}

function Popup({
  anchor,
  opener,
  items,
  activeId,
  onSelect,
  onClose,
}: {
  anchor: DOMRect;
  /** Clicking it toggles the popup, so a click there is not "outside". */
  opener: RefObject<HTMLButtonElement | null>;
  items: TabListItem[];
  activeId: string | null;
  onSelect: (id: string) => void;
  onClose: () => void;
}) {
  const t = useT();
  const ref = useRef<HTMLDivElement>(null);
  const [filter, setFilter] = useState("");
  const needle = filter.trim().toLowerCase();
  const shown = items.filter((i) => i.title.toLowerCase().includes(needle));
  // The highlighted row: the shown tab until the user types or moves.
  const [at, setAt] = useState(() =>
    Math.max(
      0,
      items.findIndex((i) => i.id === activeId),
    ),
  );
  const current = Math.min(at, shown.length - 1);

  useEffect(() => {
    const away = (e: Event) => {
      const target = e.target as Node;
      if (!ref.current?.contains(target) && !opener.current?.contains(target)) {
        onClose();
      }
    };
    window.addEventListener("pointerdown", away, true);
    window.addEventListener("blur", onClose);
    window.addEventListener("resize", onClose);
    return () => {
      window.removeEventListener("pointerdown", away, true);
      window.removeEventListener("blur", onClose);
      window.removeEventListener("resize", onClose);
    };
  }, [onClose, opener]);

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    } else if (e.key === "Enter") {
      e.preventDefault();
      const pick = shown[current];
      if (pick) onSelect(pick.id);
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (shown.length === 0) return;
      const step = e.key === "ArrowDown" ? 1 : -1;
      setAt((current + step + shown.length) % shown.length);
    }
  };

  return createPortal(
    // biome-ignore lint/a11y/noStaticElementInteractions: keys are handled on the filter box inside; this only catches Escape from the rows.
    <div
      ref={ref}
      className="menu tab-list"
      style={{
        top: anchor.bottom + 2,
        right: Math.max(4, document.documentElement.clientWidth - anchor.right),
      }}
      onKeyDown={onKeyDown}
    >
      <input
        type="text"
        className="tab-list-filter"
        placeholder={t("tabs.filter")}
        aria-label={t("tabs.filter")}
        // biome-ignore lint/a11y/noAutofocus: the popup exists to be typed into.
        autoFocus
        autoComplete="off"
        spellCheck={false}
        value={filter}
        onChange={(e) => {
          setFilter(e.target.value);
          setAt(0);
        }}
      />
      <div role="listbox" className="tab-list-items">
        {shown.length === 0 && (
          <p className="tab-list-empty">{t("tabs.noMatch")}</p>
        )}
        {shown.map((i, n) => (
          <button
            key={i.id}
            type="button"
            role="option"
            aria-selected={n === current}
            // Keeps the highlighted row in view while arrowing through a long list.
            ref={
              n === current
                ? (el) => el?.scrollIntoView({ block: "nearest" })
                : undefined
            }
            className={
              i.id === activeId
                ? "menu-item tab-list-row active"
                : "menu-item tab-list-row"
            }
            title={i.title}
            onMouseMove={() => setAt(n)}
            onClick={() => onSelect(i.id)}
          >
            {i.body}
          </button>
        ))}
      </div>
    </div>,
    document.getElementById("portal") ?? document.body,
  );
}
