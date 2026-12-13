import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";
import { useT } from "../lib/i18n";
import { IS_MAC } from "../lib/keymap";

/** The window's minimize / maximize / close buttons; macOS keeps its own traffic lights. */
export function WindowControls() {
  const t = useT();
  const [maximized, setMaximized] = useState(false);
  useEffect(() => {
    if (IS_MAC) return;
    const win = getCurrentWindow();
    const sync = () => void win.isMaximized().then(setMaximized);
    sync();
    const unlisten = win.onResized(sync);
    return () => void unlisten.then((f) => f());
  }, []);
  if (IS_MAC) return null;
  const win = getCurrentWindow();
  return (
    <div className="window-controls">
      <button
        type="button"
        className="wc"
        aria-label={t("shell.minimize")}
        title={t("shell.minimize")}
        onClick={() => void win.minimize()}
      >
        <svg viewBox="0 0 10 10" aria-hidden="true">
          <path d="M0 5.5h10" />
        </svg>
      </button>
      <button
        type="button"
        className="wc"
        aria-label={maximized ? t("shell.restore") : t("shell.maximize")}
        title={maximized ? t("shell.restore") : t("shell.maximize")}
        onClick={() => void win.toggleMaximize()}
      >
        <svg viewBox="0 0 10 10" aria-hidden="true">
          <path
            d={
              maximized ? "M2.5 2.5V.5h7v7h-2M.5 2.5h7v7h-7z" : "M.5 .5h9v9h-9z"
            }
          />
        </svg>
      </button>
      <button
        type="button"
        className="wc close"
        aria-label={t("shell.closeWindow")}
        title={t("shell.closeWindow")}
        // Goes through the close request, so the keep-tabs prompt still asks.
        onClick={() => void win.close()}
      >
        <svg viewBox="0 0 10 10" aria-hidden="true">
          <path d="M.5 .5l9 9M9.5 .5l-9 9" />
        </svg>
      </button>
    </div>
  );
}
