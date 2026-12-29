import { useEffect, useState } from "react";
import { api } from "../../../lib/api";
import { useT } from "../../../lib/i18n";
import type { AppError, Connection } from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { ErrorBox, Modal } from "../../Modal";
import { type Side, sideLabel } from "./schemaSide";

/**
 * Picks what to compare `source` with: any connection of its engine (MySQL with MariaDB, SQLite) and one of
 * its databases, and for a MySQL table (or view) source one of that database's tables and views
 * too.
 */
export function SchemaCompareDialog({
  source,
  connections,
  onClose,
  onCompare,
}: {
  source: Side;
  /** Connections of the source's engine only. */
  connections: Connection[];
  onClose: () => void;
  onCompare: (other: Side) => void;
}) {
  const t = useT();
  const tableMode = source.table !== undefined;
  const [connId, setConnId] = useState(source.conn.id);
  const [names, setNames] = useState<string[] | null>(null);
  const [db, setDb] = useState("");
  const [tables, setTables] = useState<string[] | null>(null);
  const [table, setTable] = useState("");
  const [error, setError] = useState<AppError | null>(null);
  const other = connections.find((c) => c.id === connId);
  const same =
    connId === source.conn.id &&
    db === source.db &&
    (!tableMode || table === source.table);
  const ready = other && db && (!tableMode || table) && !same;

  useEffect(() => {
    let live = true;
    setNames(null);
    setDb("");
    setError(null);
    api.listObjects(connId, []).then(
      (nodes) => {
        if (!live) return;
        const list = nodes.map((n) => n.path[0]);
        setNames(list);
        // Comparing a database with itself is pointless, so start on another one; a table
        // starts on its own database, where another table is the only other choice.
        setDb(
          tableMode && connId === source.conn.id && list.includes(source.db)
            ? source.db
            : (list.find((n) => connId !== source.conn.id || n !== source.db) ??
                ""),
        );
      },
      (e) => live && setError(toAppError(e)),
    );
    return () => {
      live = false;
    };
  }, [connId, source.conn.id, source.db, tableMode]);

  useEffect(() => {
    if (!tableMode || !db) return;
    let live = true;
    setTables(null);
    setTable("");
    api.listObjects(connId, [db]).then(
      (nodes) => {
        if (!live) return;
        const list = nodes.map((n) => n.name);
        setTables(list);
        const itself = connId === source.conn.id && db === source.db;
        // The table of the same name in another database is the likely match.
        setTable(
          (itself ? undefined : list.find((n) => n === source.table)) ??
            list.find((n) => !itself || n !== source.table) ??
            "",
        );
      },
      (e) => live && setError(toAppError(e)),
    );
    return () => {
      live = false;
    };
  }, [connId, db, source.conn.id, source.db, source.table, tableMode]);

  return (
    <Modal
      title={tableMode ? t("cmp.titleTable") : t("cmp.titleSchema")}
      onClose={onClose}
      onSubmit={() =>
        ready && onCompare({ conn: other, db, ...(tableMode ? { table } : {}) })
      }
      actions={
        <>
          <button type="button" className="btn ghost" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button type="submit" className="btn primary" disabled={!ready}>
            {t("cmp.compare")}
          </button>
        </>
      }
    >
      <div className="field">
        <span>{t("cmp.thisSide")}</span>
        <strong>{sideLabel(source)}</strong>
      </div>
      <label className="field">
        <span>{t("cmp.otherSide")}</span>
        <select value={connId} onChange={(e) => setConnId(e.target.value)}>
          {connections.map((c) => (
            <option key={c.id} value={c.id}>
              {c.name}
            </option>
          ))}
        </select>
      </label>
      <label className="field">
        <span>{t("menus.fieldDatabase")}</span>
        <select
          value={db}
          disabled={!names?.length}
          onChange={(e) => setDb(e.target.value)}
        >
          {names?.map((n) => (
            <option key={n} value={n}>
              {n}
            </option>
          )) ?? <option value="">{error ? "" : t("common.loading")}</option>}
        </select>
      </label>
      {tableMode && (
        <label className="field">
          <span>{t("cmp.table")}</span>
          <select
            value={table}
            disabled={!tables?.length}
            onChange={(e) => setTable(e.target.value)}
          >
            {tables?.map((n) => (
              <option key={n} value={n}>
                {n}
              </option>
            )) ?? (
              <option value="">
                {error || !db ? "" : t("common.loading")}
              </option>
            )}
          </select>
        </label>
      )}
      {error && <ErrorBox error={error} />}
    </Modal>
  );
}
