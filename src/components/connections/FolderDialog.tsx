import { useState } from "react";
import { api } from "../../lib/api";
import { useT } from "../../lib/i18n";
import type { AppError, Folder } from "../../lib/types";
import { folderOptions, toAppError } from "../../lib/util";
import { ErrorBox, Modal } from "../Modal";

export function FolderDialog({
  folder,
  folders,
  onClose,
  onSaved,
}: {
  /** id "" = new folder. */
  folder: Folder;
  folders: Folder[];
  onClose: () => void;
  onSaved: () => void;
}) {
  const [name, setName] = useState(folder.name);
  const [parentId, setParentId] = useState(folder.parentId);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<AppError | null>(null);

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.saveFolder({ id: folder.id, name: name.trim(), parentId });
      onSaved();
    } catch (e) {
      setError(toAppError(e));
      setBusy(false);
    }
  };

  const t = useT();
  return (
    <Modal
      title={folder.id ? t("shell.editFolder") : t("shell.newFolder")}
      onClose={onClose}
      onSubmit={save}
      actions={
        <>
          <button type="button" className="btn ghost" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button type="submit" className="btn primary" disabled={busy}>
            {busy ? t("common.saving") : t("common.save")}
          </button>
        </>
      }
    >
      <label className="field">
        <span>{t("shell.folderName")}</span>
        <input
          type="text"
          required
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
      </label>
      <label className="field">
        <span>{t("shell.folderParent")}</span>
        <select
          value={parentId ?? ""}
          onChange={(e) => setParentId(e.target.value || null)}
        >
          <option value="">{t("conn.field.root")}</option>
          {/* A folder cannot move into itself or its own subtree. */}
          {folderOptions(folders, folder.id).map((o) => (
            <option key={o.id} value={o.id}>
              {o.label}
            </option>
          ))}
        </select>
      </label>
      {error && <ErrorBox error={error} />}
    </Modal>
  );
}
