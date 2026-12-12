import { useState } from "react";
import { useT } from "../../lib/i18n";
import type { AppError, ImportPreview } from "../../lib/types";
import { connAddress, KIND_LABEL, toAppError } from "../../lib/util";
import { EngineIcon } from "../Icon";
import { ErrorBox, Modal } from "../Modal";

/** What importing a connections file would do; nothing is added until "Import". */
export function ConnectionImportDialog({
  preview,
  onClose,
  onImport,
}: {
  preview: ImportPreview;
  onClose: () => void;
  /** Adds the connections; null leaves the file's passwords out. A rejection (a wrong passphrase) keeps the dialog open to try again. */
  onImport: (passphrase: string | null) => Promise<void>;
}) {
  const t = useT();
  const [passphrase, setPassphrase] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<AppError | null>(null);
  const skipped = preview.items.filter((i) => i.duplicate).length;
  const added = preview.items.length - skipped;

  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      // An empty passphrase means "without passwords".
      await onImport(passphrase === "" ? null : passphrase);
    } catch (e) {
      setError(toAppError(e));
      setBusy(false);
    }
  };

  return (
    <Modal
      title={t("conn.import.title")}
      onClose={onClose}
      onSubmit={submit}
      actions={
        <>
          <span className="spacer" />
          <button type="button" className="btn ghost" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button
            type="submit"
            className="btn primary"
            disabled={added === 0 || busy}
          >
            {t("conn.import.confirm")}
          </button>
        </>
      }
    >
      <p className="modal-text">
        {added === 0
          ? t("conn.import.nothing")
          : t("conn.import.summary", {
              added,
              skipped,
              folders: preview.newFolders,
            })}
      </p>
      <ul className="import-list">
        {preview.items.map((item, i) => (
          <li
            // The file may hold the same name twice, so the position is the key; the list never changes.
            // biome-ignore lint/suspicious/noArrayIndexKey: see above.
            key={i}
            className={item.duplicate ? "import-row duplicate" : "import-row"}
          >
            <EngineIcon kind={item.kind} />
            <span className="import-name" title={KIND_LABEL[item.kind]}>
              {item.name}
              {item.duplicate && ` (${t("conn.import.duplicate")})`}
            </span>
            <span className="import-where" title={item.file}>
              {connAddress(item)}
            </span>
          </li>
        ))}
      </ul>
      {preview.hasSecrets ? (
        <>
          <p className="modal-text muted">{t("conn.import.sealed")}</p>
          <label className="field">
            <span>{t("conn.import.passphrase")}</span>
            <input
              type="password"
              autoComplete="off"
              spellCheck={false}
              value={passphrase}
              onChange={(e) => setPassphrase(e.target.value)}
            />
          </label>
        </>
      ) : (
        <p className="modal-text muted">{t("conn.import.passwords")}</p>
      )}
      {error && <ErrorBox error={error} />}
    </Modal>
  );
}
