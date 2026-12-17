import { useState } from "react";
import { locale, useT } from "../../../lib/i18n";
import { productionNote } from "../../../lib/protect";
import type { Connection, PgRestorePick } from "../../../lib/types";
import { formatBytes } from "../../../lib/util";
import { Modal, TypeToConfirm } from "../../Modal";
import { Found } from "../mysql/MysqlRestoreDialog";

/**
 * What the scan found in the picked file, in front of the user before it runs. Confirming runs it
 * as a background job; the notice after it is `restoreSummary` of the MySQL dialog.
 */
export function SqliteRestoreDialog({
  conn,
  pick,
  onClose,
  onRestore,
}: {
  conn: Connection;
  pick: PgRestorePick;
  onClose: () => void;
  onRestore: () => void;
}) {
  const tr = useT();
  const runParams = {
    file: pick.fileName,
    size: formatBytes(pick.bytes),
    statements: tr(
      pick.statements === 1 ? "restore.statementOne" : "restore.statementMany",
      { n: pick.statements.toLocaleString(locale()) },
    ),
    conn: conn.name,
  };
  const [typed, setTyped] = useState("");
  const dangerous = pick.dropped.total > 0;
  // A production restore that drops or empties tables asks for the connection name, like Drop table does for the table.
  const confirmName = conn.production && dangerous ? conn.name : undefined;
  const blocked =
    pick.statements === 0 ||
    (confirmName !== undefined && typed !== confirmName);

  return (
    <Modal
      title={tr("restore.title")}
      className="wide"
      onClose={onClose}
      onSubmit={() => !blocked && onRestore()}
      actions={
        <>
          <button type="button" className="btn ghost" onClick={onClose}>
            {tr("common.cancel")}
          </button>
          <button
            type="submit"
            className={
              dangerous || conn.production ? "btn danger" : "btn primary"
            }
            disabled={blocked}
          >
            {tr("restore.restore")}
          </button>
        </>
      }
    >
      <p className="modal-text">
        {/* The restore runs from this dialog, so it carries the production warning itself. */}
        {productionNote(conn)}
        {tr("restore.runA", runParams)}
        <code>{pick.fileName}</code>
        {tr("restore.runB", runParams)}
      </p>
      <ul className="scan-list">
        <Found
          list={pick.dropped}
          what={tr("pgdump.dropped")}
          danger={dangerous}
        />
        <Found list={pick.created} what={tr("pgdump.created")} />
        <Found list={pick.loaded} what={tr("pgdump.loaded")} />
        <Found list={pick.changed} what={tr("pgdump.changed")} />
        <Found list={pick.outside} what={tr("sqlitedb.restoreOutside")} />
        {pick.dropped.total +
          pick.created.total +
          pick.loaded.total +
          pick.changed.total ===
          0 && <li>{tr("pgdump.nothing")}</li>}
      </ul>
      <p className="hint">{tr("sqlitedb.restoreHint")}</p>
      {confirmName !== undefined && (
        <TypeToConfirm name={confirmName} value={typed} onChange={setTyped} />
      )}
    </Modal>
  );
}
