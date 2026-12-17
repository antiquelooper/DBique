import { useEffect, useState } from "react";
import { api } from "../../../lib/api";
import { locale, useT } from "../../../lib/i18n";
import { productionNote } from "../../../lib/protect";
import type {
  Connection,
  PgRestoreOptions,
  PgRestorePick,
} from "../../../lib/types";
import { formatBytes } from "../../../lib/util";
import { Modal, TypeToConfirm } from "../../Modal";
import { Found } from "../mysql/MysqlRestoreDialog";

/**
 * Options of a restore, with what the scan found in the picked file in front of the user.
 * Confirming hands the options on; the restore runs as a background job. The notice after it is
 * `restoreSummary` of the MySQL dialog: both engines report the same way.
 */
export function PgRestoreDialog({
  conn,
  db,
  pick,
  onClose,
  onRestore,
}: {
  conn: Connection;
  db: string;
  pick: PgRestorePick;
  onClose: () => void;
  onRestore: (options: PgRestoreOptions) => void;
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
  const [target, setTarget] = useState<"here" | "new">("here");
  const [name, setName] = useState("");
  const [carryOn, setCarryOn] = useState(false);
  const [existing, setExisting] = useState<string[]>([]);
  const [typed, setTyped] = useState("");

  useEffect(() => {
    let live = true;
    // Only to warn early; the server refuses a name that exists anyway.
    api.listObjects(conn.id, [], null).then(
      (nodes) => live && setExisting(nodes.map((n) => n.name)),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [conn.id]);

  const newName = name.trim();
  // PostgreSQL database names are case-sensitive: "Shop" and "shop" are two databases.
  const clash = target === "new" && existing.includes(newName);
  // A new database starts empty, so a DROP there loses nothing.
  const dangerous = target === "here" && pick.dropped.total > 0;
  // A production restore that drops tables asks for the database name, like Drop table does.
  const confirmName = conn.production && dangerous ? db : undefined;
  const blocked =
    pick.statements === 0 ||
    (target === "new" && (newName === "" || clash)) ||
    (confirmName !== undefined && typed !== confirmName);

  return (
    <Modal
      title={tr("restore.title")}
      className="wide"
      onClose={onClose}
      onSubmit={() =>
        !blocked &&
        onRestore({
          newDatabase: target === "new" ? newName : null,
          continueOnErrors: carryOn,
        })
      }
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
        <Found list={pick.outside} what={tr("pgdump.outside")} />
        {pick.dropped.total +
          pick.created.total +
          pick.loaded.total +
          pick.changed.total ===
          0 && <li>{tr("pgdump.nothing")}</li>}
      </ul>
      <label className="field">
        <span>{tr("restore.into")}</span>
        <select
          value={target}
          onChange={(e) => setTarget(e.target.value as "here" | "new")}
        >
          <option value="here">{tr("restore.here", { db })}</option>
          <option value="new">{tr("restore.new")}</option>
        </select>
      </label>
      {target === "new" && (
        <>
          <label className="field">
            <span>{tr("menus.name")}</span>
            <input
              type="text"
              value={name}
              // biome-ignore lint/a11y/noAutofocus: the field that was just asked for.
              autoFocus
              spellCheck={false}
              autoComplete="off"
              onChange={(e) => setName(e.target.value)}
            />
          </label>
          <p className="hint">
            {clash ? tr("restore.clash") : tr("pgdump.createdFirst")}
          </p>
        </>
      )}
      <label className="check">
        <input
          type="checkbox"
          checked={carryOn}
          onChange={(e) => setCarryOn(e.target.checked)}
        />
        {tr("restore.carryOn")}
      </label>
      <p className="hint">
        {tr(carryOn ? "pgdump.carryOnHint" : "pgdump.carryOffHint")}
      </p>
      {confirmName !== undefined && (
        <TypeToConfirm name={confirmName} value={typed} onChange={setTyped} />
      )}
    </Modal>
  );
}
