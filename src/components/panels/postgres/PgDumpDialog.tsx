import { useEffect, useState } from "react";
import { api } from "../../../lib/api";
import { locale, type TextKey, t, useT } from "../../../lib/i18n";
import type {
  AppError,
  Connection,
  DumpContent,
  PgDumpOptions,
  PgDumpPlan,
  PgDumpReport,
} from "../../../lib/types";
import { formatBytes, formatMs, toAppError } from "../../../lib/util";
import { ErrorBox, Modal } from "../../Modal";

const unit = (n: number, one: TextKey, many: TextKey) =>
  t(n === 1 ? one : many, { n: n.toLocaleString(locale()) });

/** The notice text after a dump. */
export function pgDumpSummary(db: string, r: PgDumpReport) {
  const objects = [
    unit(r.tables, "dump.tableOne", "dump.tableMany"),
    unit(r.views, "dump.viewOne", "dump.viewMany"),
    ...(r.triggers
      ? [unit(r.triggers, "dump.triggerOne", "dump.triggerMany")]
      : []),
    ...(r.routines
      ? [unit(r.routines, "dump.routineOne", "dump.routineMany")]
      : []),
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

const DEFAULTS: PgDumpOptions = {
  content: "both",
  schemas: null,
  dropObjects: true,
  triggers: true,
  routines: true,
  replica: true,
};

/** Options of a database dump. Confirming hands them on; the save dialog follows. */
export function PgDumpDialog({
  conn,
  db,
  onClose,
  onDump,
}: {
  conn: Connection;
  db: string;
  onClose: () => void;
  onDump: (options: PgDumpOptions) => void;
}) {
  const tr = useT();
  const [plan, setPlan] = useState<PgDumpPlan | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [options, setOptions] = useState(DEFAULTS);
  const [allSchemas, setAllSchemas] = useState(true);
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());

  useEffect(() => {
    let live = true;
    api.postgresDumpPlan(conn.id, db).then(
      (p) => live && setPlan(p),
      (e) => live && setError(toAppError(e)),
    );
    return () => {
      live = false;
    };
  }, [conn.id, db]);

  const set = <K extends keyof PgDumpOptions>(
    key: K,
    value: PgDumpOptions[K],
  ) => setOptions((o) => ({ ...o, [key]: value }));
  const structure = options.content !== "data";
  const blocked = !plan || (!allSchemas && picked.size === 0);
  const toggle = (name: string) =>
    setPicked((p) => {
      const next = new Set(p);
      if (!next.delete(name)) next.add(name);
      return next;
    });

  return (
    <Modal
      title={tr("dump.title", { db })}
      className="wide"
      onClose={onClose}
      onSubmit={() => {
        if (!plan || blocked) return;
        // Schema order is the server's, not the order the boxes were ticked.
        onDump({
          ...options,
          schemas: allSchemas
            ? null
            : plan.schemas.map((s) => s.name).filter((n) => picked.has(n)),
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
        <span>{tr("pgdump.schemas")}</span>
        <select
          value={allSchemas ? "all" : "selected"}
          onChange={(e) => setAllSchemas(e.target.value === "all")}
        >
          <option value="all">
            {tr("pgdump.allSchemas")}
            {plan && ` (${plan.schemas.length})`}
          </option>
          <option value="selected">{tr("pgdump.selectedSchemas")}</option>
        </select>
      </label>
      {!allSchemas && plan && (
        <div className="pick">
          <div className="pick-bar">
            <button
              type="button"
              className="btn compact ghost"
              onClick={() =>
                setPicked(new Set(plan.schemas.map((s) => s.name)))
              }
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
                total: plan.schemas.length,
              })}
            </span>
          </div>
          <div className="pick-list">
            {plan.schemas.map((s) => (
              <label key={s.name} className="pick-item">
                <input
                  type="checkbox"
                  checked={picked.has(s.name)}
                  onChange={() => toggle(s.name)}
                />
                <span className="pick-name">{s.name}</span>
                <span className="pick-meta">
                  {unit(s.tables, "dump.tableOne", "dump.tableMany")}
                  {" · "}
                  {unit(s.views, "dump.viewOne", "dump.viewMany")}
                  {" · "}
                  {tr("dump.tableMeta", {
                    rows: s.rows.toLocaleString(locale()),
                    size: formatBytes(s.bytes),
                  })}
                </span>
              </label>
            ))}
            {plan.schemas.length === 0 && (
              <span className="pick-meta">{tr("pgdump.noSchemas")}</span>
            )}
          </div>
        </div>
      )}
      {!allSchemas && <p className="hint">{tr("pgdump.partialHint")}</p>}
      <label className="check">
        <input
          type="checkbox"
          checked={options.dropObjects}
          disabled={!structure}
          onChange={(e) => set("dropObjects", e.target.checked)}
        />
        {tr("dump.dropIfExists")}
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
          </label>
          <label className="check">
            <input
              type="checkbox"
              checked={options.routines}
              disabled={!structure}
              onChange={(e) => set("routines", e.target.checked)}
            />
            {tr("dump.routines")}
          </label>
        </div>
      </div>
      {!structure && (
        <label className="check">
          <input
            type="checkbox"
            checked={options.replica}
            onChange={(e) => set("replica", e.target.checked)}
          />
          {tr("pgdump.replica")}
        </label>
      )}
      <p className="hint">
        {structure
          ? tr("pgdump.ownersHint")
          : tr(options.replica ? "pgdump.replicaHint" : "pgdump.dataOnlyHint")}
      </p>
      {error && <ErrorBox error={error} />}
    </Modal>
  );
}
