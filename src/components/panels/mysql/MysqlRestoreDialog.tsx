import { useEffect, useState } from "react";
import { api } from "../../../lib/api";
import { locale, t, useT } from "../../../lib/i18n";
import { productionNote } from "../../../lib/protect";
import type {
  Connection,
  NameList,
  RestoreOptions,
  RestorePick,
  RestoreReport,
} from "../../../lib/types";
import { formatBytes, formatMs } from "../../../lib/util";
import { Modal, TypeToConfirm } from "../../Modal";
import { restorePreview } from "./restorePreview";

const num = (n: number) => n.toLocaleString(locale());

/** The notice text after a restore; with failures it lists the ones the report kept. */
export function restoreSummary(r: RestoreReport) {
  const notes = [
    ...(r.skipped ? [t("restore.skipped", { n: num(r.skipped) })] : []),
    ...(r.failed ? [t("restore.failed", { n: num(r.failed) })] : []),
  ];
  const counts = notes.length ? ` (${notes.join(", ")})` : "";
  const statements = t(
    r.statements === 1 ? "restore.statementOne" : "restore.statementMany",
    { n: num(r.statements) },
  );
  let text = `${t("restore.summary", { db: r.database, statements, counts, time: formatMs(r.elapsedMs) })}\n${r.path}`;
  if (r.failed > 0) {
    text += `\n\n${t("restore.failedHeader")}\n${r.failures.map((f) => `#${f.number}: ${f.message}`).join("\n")}`;
    if (r.failed > r.failures.length) {
      text += `\n${t("restore.more", { n: num(r.failed - r.failures.length) })}`;
    }
  }
  return text;
}

/** One line of the scan: what the file does to which names. */
export function Found({
  list,
  what,
  danger,
}: {
  list: NameList;
  what: string;
  danger?: boolean;
}) {
  const tr = useT();
  if (list.total === 0) return null;
  const more = list.total - list.names.length;
  return (
    <li className={danger ? "scan-danger" : undefined}>
      <strong>
        {what} ({num(list.total)})
      </strong>
      <span className="scan-names">
        {list.names.join(", ")}
        {more > 0 && `, ${tr("restore.more", { n: num(more) })}`}
      </span>
    </li>
  );
}

/**
 * Options of a restore, with what the scan found in the picked file in front of
 * the user. Confirming hands the options on; the restore runs as a background job.
 */
export function MysqlRestoreDialog({
  conn,
  db,
  pick,
  onClose,
  onRestore,
}: {
  conn: Connection;
  db: string;
  pick: RestorePick;
  onClose: () => void;
  onRestore: (options: RestoreOptions) => void;
}) {
  const tr = useT();
  const runParams = {
    file: pick.fileName,
    size: formatBytes(pick.bytes),
    statements: tr(
      pick.statements === 1 ? "restore.statementOne" : "restore.statementMany",
      { n: num(pick.statements) },
    ),
    conn: conn.name,
  };
  const [target, setTarget] = useState<"here" | "new">("here");
  const [name, setName] = useState("");
  const [ignore, setIgnore] = useState(true);
  const [carryOn, setCarryOn] = useState(false);
  const [existing, setExisting] = useState<string[]>([]);
  const [typed, setTyped] = useState("");

  useEffect(() => {
    let live = true;
    // Only to warn early; the server refuses a name that exists anyway.
    api.listObjects(conn.id, [], null).then(
      (nodes) => live && setExisting(nodes.map((n) => n.name.toLowerCase())),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [conn.id]);

  const newName = name.trim();
  const clash = target === "new" && existing.includes(newName.toLowerCase());
  const preview = restorePreview(pick, target === "new", ignore);
  // A production restore that drops tables asks for the name, like Drop table does: the database
  // it restores into, or for a new database (which reaches other ones) the connection.
  const confirmName =
    conn.production && preview.dangerous
      ? target === "new"
        ? conn.name
        : db
      : undefined;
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
          ignoreDatabaseStatements: ignore,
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
              preview.dangerous || conn.production
                ? "btn danger"
                : "btn primary"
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
          list={preview.dropped}
          what={tr("restore.dropped")}
          danger={preview.dangerous}
        />
        <Found list={preview.created} what={tr("restore.created")} />
        <Found list={pick.routines} what={tr("restore.routines")} />
        <Found
          list={preview.outside}
          what={tr(ignore ? "restore.dbSkipped" : "restore.dbRun")}
          danger={!ignore}
        />
        {preview.dropped.total + preview.created.total + pick.routines.total ===
          0 && <li>{tr("restore.nothing")}</li>}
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
            {clash ? tr("restore.clash") : tr("restore.createdFirst")}
          </p>
        </>
      )}
      <label className="check">
        <input
          type="checkbox"
          checked={ignore}
          onChange={(e) => setIgnore(e.target.checked)}
        />
        {tr("restore.ignore")}
      </label>
      {!ignore && <p className="hint">{tr("restore.ignoreHint")}</p>}
      <label className="check">
        <input
          type="checkbox"
          checked={carryOn}
          onChange={(e) => setCarryOn(e.target.checked)}
        />
        {tr("restore.carryOn")}
      </label>
      <p className="hint">{tr("restore.carryOnHint")}</p>
      {confirmName !== undefined && (
        <TypeToConfirm name={confirmName} value={typed} onChange={setTyped} />
      )}
    </Modal>
  );
}
