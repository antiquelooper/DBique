import { useEffect, useState } from "react";
import { api } from "../../../lib/api";
import { useT } from "../../../lib/i18n";
import type {
  AppError,
  Connection,
  DumpContent,
  SqliteDumpOptions,
} from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { ErrorBox, Modal } from "../../Modal";

/** Options of a SQLite dump. Confirming hands them on; the save dialog follows. */
export function SqliteDumpDialog({
  conn,
  db,
  onClose,
  onDump,
}: {
  conn: Connection;
  db: string;
  onClose: () => void;
  onDump: (options: SqliteDumpOptions) => void;
}) {
  const tr = useT();
  const [tables, setTables] = useState<string[] | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [content, setContent] = useState<DumpContent>("both");
  const [allTables, setAllTables] = useState(true);
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());

  useEffect(() => {
    let live = true;
    // The sidebar's listing: tables and views of `main`, views marked.
    api.listObjects(conn.id, [db], null).then(
      (nodes) =>
        live &&
        setTables(nodes.filter((n) => n.meta !== "view").map((n) => n.name)),
      (e) => live && setError(toAppError(e)),
    );
    return () => {
      live = false;
    };
  }, [conn.id, db]);

  const blocked = !tables || (!allTables && picked.size === 0);
  const toggle = (name: string) =>
    setPicked((p) => {
      const next = new Set(p);
      if (!next.delete(name)) next.add(name);
      return next;
    });

  return (
    <Modal
      title={tr("dump.title", { db: conn.name })}
      className="wide"
      onClose={onClose}
      onSubmit={() => {
        if (!tables || blocked) return;
        // In the listing's order, not the order the boxes were ticked.
        onDump({
          content,
          tables: allTables ? null : tables.filter((n) => picked.has(n)),
        });
      }}
      actions={
        <>
          <button type="button" className="btn ghost" onClick={onClose}>
            {tr("common.cancel")}
          </button>
          <button type="submit" className="btn primary" disabled={blocked}>
            {tr("menus.chooseFile")}
          </button>
        </>
      }
    >
      <label className="field">
        <span>{tr("dump.content")}</span>
        <select
          value={content}
          onChange={(e) => setContent(e.target.value as DumpContent)}
        >
          <option value="both">{tr("dump.both")}</option>
          <option value="structure">{tr("dump.structure")}</option>
          <option value="data">{tr("dump.data")}</option>
        </select>
      </label>
      <label className="field">
        <span>{tr("dump.tables")}</span>
        <select
          value={allTables ? "all" : "selected"}
          onChange={(e) => setAllTables(e.target.value === "all")}
        >
          <option value="all">
            {tr("dump.allTables")}
            {tables && ` (${tables.length})`}
          </option>
          <option value="selected">{tr("dump.selectedTables")}</option>
        </select>
      </label>
      {!allTables && tables && (
        <div className="pick">
          <div className="pick-bar">
            <button
              type="button"
              className="btn compact ghost"
              onClick={() => setPicked(new Set(tables))}
            >
              {tr("menus.syncSelectAll")}
            </button>
            <button
              type="button"
              className="btn compact ghost"
              onClick={() => setPicked(new Set())}
            >
              {tr("dump.selectNone")}
            </button>
            <span className="pick-count">
              {tr("menus.syncSelected", {
                n: picked.size,
                total: tables.length,
              })}
            </span>
          </div>
          <div className="pick-list">
            {tables.map((name) => (
              <label key={name} className="pick-item">
                <input
                  type="checkbox"
                  checked={picked.has(name)}
                  onChange={() => toggle(name)}
                />
                <span className="pick-name">{name}</span>
              </label>
            ))}
            {tables.length === 0 && (
              <span className="pick-meta">{tr("dump.noTables")}</span>
            )}
          </div>
        </div>
      )}
      {!allTables && <p className="hint">{tr("sqlitedb.dumpPartialHint")}</p>}
      {content === "data" && (
        <p className="hint">{tr("sqlitedb.dumpDataOnlyHint")}</p>
      )}
      {error && <ErrorBox error={error} />}
    </Modal>
  );
}
