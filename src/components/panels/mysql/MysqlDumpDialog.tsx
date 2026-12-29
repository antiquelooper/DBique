import { useEffect, useState } from "react";
import { api } from "../../../lib/api";
import { locale, type TextKey, t, useT } from "../../../lib/i18n";
import type {
  AppError,
  Connection,
  DumpContent,
  DumpOptions,
  DumpPlan,
  DumpReport,
  InsertMode,
} from "../../../lib/types";
import { formatBytes, formatMs, toAppError } from "../../../lib/util";
import { ErrorBox, Modal } from "../../Modal";

const unit = (n: number, one: TextKey, many: TextKey) =>
  t(n === 1 ? one : many, { n: n.toLocaleString(locale()) });

/** The notice text after a dump. */
export function dumpSummary(db: string, r: DumpReport) {
  const objects = [
    unit(r.tables, "dump.tableOne", "dump.tableMany"),
    unit(r.views, "dump.viewOne", "dump.viewMany"),
    ...(r.sequences
      ? [unit(r.sequences, "dump.sequenceOne", "dump.sequenceMany")]
      : []),
    ...(r.triggers
      ? [unit(r.triggers, "dump.triggerOne", "dump.triggerMany")]
      : []),
    ...(r.routines
      ? [unit(r.routines, "dump.routineOne", "dump.routineMany")]
      : []),
    ...(r.events ? [unit(r.events, "dump.eventOne", "dump.eventMany")] : []),
  ];
  const summary = t("dump.summary", {
    db,
    objects: objects.join(", "),
    rows: unit(r.rows, "dump.rowOne", "dump.rowMany"),
    size: formatBytes(r.bytes),
    time: formatMs(r.elapsedMs),
  });
  return `${summary}\n${r.path}`;
}

const DEFAULTS: DumpOptions = {
  content: "both",
  tables: null,
  dropObjects: true,
  createDatabase: false,
  triggers: true,
  routines: true,
  events: false,
  insert: "insert",
};

/** Options of a database dump. Confirming hands them on; the save dialog follows. */
export function MysqlDumpDialog({
  conn,
  db,
  onClose,
  onDump,
}: {
  conn: Connection;
  db: string;
  onClose: () => void;
  onDump: (options: DumpOptions) => void;
}) {
  const tr = useT();
  const [plan, setPlan] = useState<DumpPlan | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [options, setOptions] = useState(DEFAULTS);
  const [allTables, setAllTables] = useState(true);
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());

  useEffect(() => {
    let live = true;
    api.mysqlDumpPlan(conn.id, db).then(
      (p) => live && setPlan(p),
      (e) => live && setError(toAppError(e)),
    );
    return () => {
      live = false;
    };
  }, [conn.id, db]);

  const set = <K extends keyof DumpOptions>(key: K, value: DumpOptions[K]) =>
    setOptions((o) => ({ ...o, [key]: value }));
  const structure = options.content !== "data";
  const data = options.content !== "structure";
  const blocked = !plan || (!allTables && picked.size === 0);
  const versioned = (plan?.tables ?? [])
    .filter((t) => t.versioned && (allTables || picked.has(t.name)))
    .map((t) => t.name);
  const toggle = (name: string) =>
    setPicked((p) => {
      const next = new Set(p);
      if (!next.delete(name)) next.add(name);
      return next;
    });
  const count = (n: number | undefined) => (n === undefined ? "" : ` (${n})`);

  return (
    <Modal
      title={tr("dump.title", { db })}
      className="wide"
      onClose={onClose}
      onSubmit={() => {
        if (!plan || blocked) return;
        // Table order is the server's, not the order the boxes were ticked.
        onDump({
          ...options,
          tables: allTables
            ? null
            : plan.tables.map((t) => t.name).filter((n) => picked.has(n)),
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
          value={options.content}
          onChange={(e) => set("content", e.target.value as DumpContent)}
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
            {count(plan?.tables.length)}
          </option>
          <option value="selected">{tr("dump.selectedTables")}</option>
        </select>
      </label>
      {!allTables && plan && (
        <div className="pick">
          <div className="pick-bar">
            <button
              type="button"
              className="btn compact ghost"
              onClick={() => setPicked(new Set(plan.tables.map((t) => t.name)))}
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
                total: plan.tables.length,
              })}
            </span>
          </div>
          <div className="pick-list">
            {plan.tables.map((t) => (
              <label key={t.name} className="pick-item">
                <input
                  type="checkbox"
                  checked={picked.has(t.name)}
                  onChange={() => toggle(t.name)}
                />
                <span className="pick-name">{t.name}</span>
                <span className="pick-meta">
                  {tr("dump.tableMeta", {
                    rows: t.rows.toLocaleString(locale()),
                    size: formatBytes(t.bytes),
                  })}
                </span>
              </label>
            ))}
            {plan.tables.length === 0 && (
              <span className="pick-meta">{tr("dump.noTables")}</span>
            )}
          </div>
        </div>
      )}
      {!allTables && <p className="hint">{tr("dump.partialHint")}</p>}
      {data && versioned.length > 0 && (
        <p className="hint danger" role="status">
          {tr(
            structure && options.dropObjects
              ? "dump.historyDropHint"
              : "dump.historyHint",
            {
              tables:
                versioned.slice(0, 5).join(", ") +
                (versioned.length > 5 ? ", …" : ""),
            },
          )}
        </p>
      )}
      <label className="check">
        <input
          type="checkbox"
          checked={options.dropObjects}
          disabled={!structure}
          onChange={(e) => set("dropObjects", e.target.checked)}
        />
        {tr("dump.dropIfExists")}
      </label>
      <label className="check">
        <input
          type="checkbox"
          checked={options.createDatabase}
          onChange={(e) => set("createDatabase", e.target.checked)}
        />
        {tr("dump.createDb")}
      </label>
      <div className="field">
        <span>{tr("dump.also")}</span>
        <div className="checks">
          <label className="check">
            <input
              type="checkbox"
              checked={options.triggers}
              disabled={!structure}
              onChange={(e) => set("triggers", e.target.checked)}
            />
            {tr("dump.triggers")}
            {count(plan?.triggers)}
          </label>
          <label className="check">
            <input
              type="checkbox"
              checked={options.routines}
              disabled={!structure}
              onChange={(e) => set("routines", e.target.checked)}
            />
            {tr("dump.routines")}
            {count(plan?.routines)}
          </label>
          <label className="check">
            <input
              type="checkbox"
              checked={options.events}
              disabled={!structure}
              onChange={(e) => set("events", e.target.checked)}
            />
            {tr("dump.events")}
            {count(plan?.events)}
          </label>
        </div>
      </div>
      <label className="field">
        <span>{tr("dump.rowsAs")}</span>
        <select
          value={options.insert}
          disabled={!data}
          onChange={(e) => set("insert", e.target.value as InsertMode)}
        >
          <option value="insert">INSERT</option>
          <option value="ignore">{tr("dump.ignore")}</option>
          <option value="replace">{tr("dump.replace")}</option>
        </select>
      </label>
      {!structure && <p className="hint">{tr("dump.dataOnlyHint")}</p>}
      {error && <ErrorBox error={error} />}
    </Modal>
  );
}
