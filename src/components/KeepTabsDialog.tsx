import { useEffect, useRef } from "react";
import { useT } from "../lib/i18n";
import { Modal } from "./Modal";

export type KeepChoice = "never" | "not" | "always";

/** Shown when the window closes with query tabs open and "Restore tabs on startup" is Ask. Esc keeps the window open. */
export function KeepTabsDialog({
  count,
  onChoose,
  onCancel,
}: {
  count: number;
  onChoose: (choice: KeepChoice) => void;
  onCancel: () => void;
}) {
  const t = useT();
  const notNow = useRef<HTMLButtonElement>(null);
  // After Modal's own effect has shown the dialog, which would focus the first button.
  useEffect(() => notNow.current?.focus(), []);
  return (
    <Modal
      title={t("tabs.keepTitle")}
      className="confirm"
      closeButton={false}
      onClose={onCancel}
      onSubmit={() => onChoose("always")}
      actions={
        <>
          <button
            type="button"
            className="btn ghost"
            onClick={() => onChoose("never")}
          >
            {t("tabs.keepNever")}
          </button>
          <span className="spacer" />
          {/* The choice that decides nothing for later has the focus: a stray Enter should not turn saving on or off for good. */}
          <button
            ref={notNow}
            type="button"
            className="btn"
            onClick={() => onChoose("not")}
          >
            {t("tabs.keepNot")}
          </button>
          <button type="submit" className="btn primary">
            {t("tabs.keepAlways")}
          </button>
        </>
      }
    >
      <p className="modal-text">{t("tabs.keepMessage", { n: count })}</p>
      <p className="modal-text muted small">{t("tabs.keepHint")}</p>
    </Modal>
  );
}
