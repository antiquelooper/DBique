import { useEffect, useState } from "react";
import { api } from "../../../lib/api";
import { useT } from "../../../lib/i18n";
import type { AppError, Connection } from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { ErrorBox, Modal } from "../../Modal";
import { type Side, sideLabel } from "../mysql/schemaSide";

/**
 * Picks the schema to compare `source` with: any PostgreSQL connection, one of its databases and
 * one of that database's schemas.
 */
export function SchemaCompareDialog({
  source,
  connections,
  onClose,
  onCompare,
}: {
  source: Side;
  /** PostgreSQL connections only. */
  connections: Connection[];
  onClose: () => void;
  onCompare: (other: Side) => void;
}) {
  const t = useT();
  const [connId, setConnId] = useState(source.conn.id);
  const [databases, setDatabases] = useState<string[] | null>(null);
  const [db, setDb] = useState("");
  const [schemas, setSchemas] = useState<string[] | null>(null);
  const [schema, setSchema] = useState("");
  const [error, setError] = useState<AppError | null>(null);
  const other = connections.find((c) => c.id === connId);
  const same =
    connId === source.conn.id && db === source.db && schema === source.schema;
  const ready = other && db && schema && !same;

  useEffect(() => {
    let live = true;
    setDatabases(null);
    setDb("");
    setError(null);
    api.listObjects(connId, [], null).then(
      (nodes) => {
        if (!live) return;
        const list = nodes.map((n) => n.path[0]);
        setDatabases(list);
        // The database of the same name is the likely match, and for the same connection its
        // other schemas are the choice.
        setDb(list.includes(source.db) ? source.db : (list[0] ?? ""));
      },
      (e) => live && setError(toAppError(e)),
    );
    return () => {
      live = false;
    };
  }, [connId, source.db]);

  useEffect(() => {
    if (!db) return;
    let live = true;
    setSchemas(null);
    setSchema("");
    api.listObjects(connId, [db], null).then(
      (nodes) => {
        if (!live) return;
        const list = nodes.map((n) => n.name);
        setSchemas(list);
        const itself = connId === source.conn.id && db === source.db;
        setSchema(
          (itself ? undefined : list.find((n) => n === source.schema)) ??
            list.find((n) => !itself || n !== source.schema) ??
            "",
        );
      },
      (e) => live && setError(toAppError(e)),
    );
    return () => {
      live = false;
    };
  }, [connId, db, source.conn.id, source.db, source.schema]);

  return (
    <Modal
      title={t("cmp.titleSchema")}
      onClose={onClose}
      onSubmit={() => ready && onCompare({ conn: other, db, schema })}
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
          disabled={!databases?.length}
          onChange={(e) => setDb(e.target.value)}
        >
          {databases?.map((n) => (
            <option key={n} value={n}>
              {n}
            </option>
          )) ?? <option value="">{error ? "" : t("common.loading")}</option>}
        </select>
      </label>
      <label className="field">
        <span>{t("pgsync.schema")}</span>
        <select
          value={schema}
          disabled={!schemas?.length}
          onChange={(e) => setSchema(e.target.value)}
        >
          {schemas?.map((n) => (
            <option key={n} value={n}>
              {n}
            </option>
          )) ?? (
            <option value="">{error || !db ? "" : t("common.loading")}</option>
          )}
        </select>
      </label>
      {error && <ErrorBox error={error} />}
    </Modal>
  );
}
