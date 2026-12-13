import {
  type KeyboardEvent,
  type RefObject,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { Icon } from "./Icon";

export type MenuEntry =
  | {
      label: string;
      onSelect: () => void;
      danger?: boolean;
      /** Shows a check before the label, for a toggle that is on. */
      checked?: boolean;
      disabled?: boolean;
    }
  /** A submenu: opens to the side on hover, Enter or →; ← goes back. */
  | { label: string; items: MenuEntry[]; disabled?: boolean }
  | "separator";

const MARGIN = 4;

/** Keeps a fixed-position box inside the viewport; `flipX` is its right edge when it overflows on the right. */
function place(el: HTMLElement, x: number, y: number, flipX?: number) {
  const { clientWidth, clientHeight } = document.documentElement;
  const { width, height } = el.getBoundingClientRect();
  const left =
    flipX !== undefined && x + width > clientWidth - MARGIN ? flipX - width : x;
  el.style.left = `${Math.max(MARGIN, Math.min(left, clientWidth - width - MARGIN))}px`;
  el.style.top = `${Math.max(MARGIN, Math.min(y, clientHeight - height - MARGIN))}px`;
}

/**
 * A menu at the cursor, kept inside the viewport. Esc, a click elsewhere, a resize or the window
 * losing focus close it; arrow keys move and Enter picks. `onClose` must be stable.
 */
export function ContextMenu({
  x,
  y,
  items,
  onClose,
  className,
}: {
  x: number;
  y: number;
  items: MenuEntry[];
  onClose: () => void;
  /** Extra class on the top panel, e.g. to cap its height. */
  className?: string;
}) {
  const ref = useRef<HTMLDivElement>(null);
  // Where focus was, so it can return there instead of dropping to <body>.
  const [opener] = useState(() => document.activeElement);

  // Before paint: the menu's size is only known once it is rendered.
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    place(el, x, y);
    el.focus({ preventScroll: true });
  }, [x, y]);

  useEffect(() => {
    const away = (e: Event) => {
      if (!ref.current?.contains(e.target as Node)) onClose();
    };
    window.addEventListener("pointerdown", away, true);
    window.addEventListener("wheel", away, true);
    window.addEventListener("blur", onClose);
    window.addEventListener("resize", onClose);
    return () => {
      window.removeEventListener("pointerdown", away, true);
      window.removeEventListener("wheel", away, true);
      window.removeEventListener("blur", onClose);
      window.removeEventListener("resize", onClose);
    };
  }, [onClose]);

  useEffect(
    () => () => {
      // Only when focus fell to <body> (the focused item left the DOM); a dialog the item opened keeps it.
      if (
        opener instanceof HTMLElement &&
        document.activeElement === document.body
      ) {
        opener.focus({ preventScroll: true });
      }
    },
    [opener],
  );

  return createPortal(
    <MenuPanel
      panelRef={ref}
      items={items}
      onClose={onClose}
      className={className}
    />,
    // Inside .app, so the menu inherits the UI font and its size.
    document.getElementById("portal") ?? document.body,
  );
}

function MenuPanel({
  panelRef,
  items,
  onClose,
  onBack,
  className,
}: {
  panelRef: RefObject<HTMLDivElement | null>;
  items: MenuEntry[];
  onClose: () => void;
  /** Submenus: closes this one and focuses its parent item (← key). */
  onBack?: () => void;
  className?: string;
}) {
  const [open, setOpen] = useState<number | null>(null);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const panel = panelRef.current;
    if (!panel) return;
    // Only this panel's own items; keys from an open submenu that it did not handle stop here unused.
    const own = [
      ...panel.querySelectorAll<HTMLButtonElement>(
        ":scope > button:not(:disabled)",
      ),
    ];
    const at = own.indexOf(document.activeElement as HTMLButtonElement);
    if (at < 0 && e.target !== panel) return;
    let next: number;
    switch (e.key) {
      case "Escape":
      case "Tab":
        e.preventDefault();
        onClose();
        return;
      case "ArrowLeft":
        if (!onBack) return;
        e.preventDefault();
        e.stopPropagation();
        onBack();
        return;
      case "ArrowDown":
        next = at + 1;
        break;
      case "ArrowUp":
        next = at < 0 ? own.length - 1 : at - 1;
        break;
      case "Home":
        next = 0;
        break;
      case "End":
        next = own.length - 1;
        break;
      default:
        return;
    }
    e.preventDefault();
    e.stopPropagation();
    own[(next + own.length) % own.length]?.focus();
  };

  return (
    <div
      ref={panelRef}
      className={
        onBack ? "menu submenu" : className ? `menu ${className}` : "menu"
      }
      role="menu"
      tabIndex={-1}
      onKeyDown={onKeyDown}
      onContextMenu={(e) => e.preventDefault()}
      // A long menu scrolls; wheel elsewhere closes it.
      onWheel={(e) => e.stopPropagation()}
    >
      {items.map((item, i) => {
        if (item === "separator") {
          // biome-ignore lint/suspicious/noArrayIndexKey: static list, separators have no identity.
          return <hr key={i} className="menu-sep" />;
        }
        if ("items" in item) {
          return (
            <Submenu
              key={item.label}
              label={item.label}
              items={item.items}
              disabled={item.disabled}
              open={open === i}
              setOpen={(o) => setOpen(o ? i : null)}
              onClose={onClose}
            />
          );
        }
        return (
          <button
            key={item.label}
            type="button"
            role="menuitem"
            className={item.danger ? "menu-item danger" : "menu-item"}
            disabled={item.disabled}
            onMouseMove={(e) => {
              e.currentTarget.focus({ preventScroll: true });
              setOpen(null);
            }}
            onClick={() => {
              item.onSelect();
              onClose();
            }}
          >
            {/* A choice list reserves the check's column so the labels line up. */}
            {item.checked !== undefined && (
              <span className="menu-check">
                {item.checked && <Icon name="check" />}
              </span>
            )}
            {item.label}
          </button>
        );
      })}
    </div>
  );
}

function Submenu({
  label,
  items,
  disabled,
  open,
  setOpen,
  onClose,
}: {
  label: string;
  items: MenuEntry[];
  disabled?: boolean;
  open: boolean;
  setOpen: (open: boolean) => void;
  onClose: () => void;
}) {
  const button = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  // Set when the keyboard opened it, so its first item takes focus.
  const focusFirst = useRef(false);

  useLayoutEffect(() => {
    const el = panel.current;
    const b = button.current;
    if (!open || !el || !b) return;
    const r = b.getBoundingClientRect();
    place(el, r.right + 2, r.top - 5, r.left - 2);
    if (focusFirst.current) {
      focusFirst.current = false;
      el.querySelector<HTMLButtonElement>(
        ":scope > button:not(:disabled)",
      )?.focus({ preventScroll: true });
    }
  }, [open]);

  const openByKey = () => {
    focusFirst.current = true;
    setOpen(true);
  };

  return (
    <>
      <button
        ref={button}
        type="button"
        role="menuitem"
        aria-haspopup="menu"
        aria-expanded={open}
        className="menu-item has-submenu"
        disabled={disabled}
        onMouseMove={(e) => {
          e.currentTarget.focus({ preventScroll: true });
          if (!open) setOpen(true);
        }}
        onClick={openByKey}
        onKeyDown={(e) => {
          if (e.key === "ArrowRight") {
            e.preventDefault();
            e.stopPropagation();
            openByKey();
          }
        }}
      >
        {label}
        <span className="menu-arrow" aria-hidden="true">
          <Icon name="chevron" />
        </span>
      </button>
      {open && (
        <MenuPanel
          panelRef={panel}
          items={items}
          onClose={onClose}
          onBack={() => {
            setOpen(false);
            button.current?.focus({ preventScroll: true });
          }}
        />
      )}
    </>
  );
}
