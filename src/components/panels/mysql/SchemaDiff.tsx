import { DiffEditor } from "@monaco-editor/react";
import type { editor } from "monaco-editor/editor";
import { useEffect, useRef, useState } from "react";
import { api } from "../../../lib/api";
import type { Host } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import type { AppError, Connection, MysqlSchemaDdl } from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { editorTheme, LANGUAGE } from "../../../monaco";
import { Icon } from "../../Icon";
import { ErrorBox } from "../../Modal";
import { SchemaSyncDialog as PgSchemaSyncDialog } from "../postgres/SchemaSyncDialog";
import { SchemaSyncDialog } from "./SchemaSyncDialog";

/** One side of a comparison: a database (SQLite: `main` or an attached one), or one table or view of it; PostgreSQL: a schema of it. */
export interface Side {
  conn: Connection;
  db: string;
  /** PostgreSQL only. */
  schema?: string;
  table?: string;
}

export const sideLabel = ({ conn, db, schema, table }: Side) =>
  [conn.name, db, schema, table].filter((p) => p !== undefined).join(".");

const loadDdl = ({ conn, db, schema, table }: Side) =>
  conn.kind === "postgres"
    ? api.postgresSchemaDdl(conn.id, db, schema ?? "")
    : conn.kind === "sqlite"
      ? api.sqliteSchemaDdl(conn.id, db)
      : api.mysqlSchemaDdl(conn.id, db, table ?? null);

type Load =
  | { status: "loading" }
  | { status: "error"; error: AppError }
  | { status: "ready"; left: MysqlSchemaDdl; right: MysqlSchemaDdl };

/**
 * two databases', tables' or views' CREATE statements side by side,
 * read-only. Sync SQL turns what differs into a script that makes the right side
 * like the left, to review and apply on B or to copy.
 */
export function SchemaDiff({
  left,
  right,
  hidden,
  dark,
  options,
  host,
}: {
  left: Side;
  right: Side;
  hidden: boolean;
  dark: boolean;
  options: editor.IStandaloneEditorConstructionOptions;
  host: Host;
}) {
  const t = useT();
  // PostgreSQL's dialog serves SQLite too.
  const Sync =
    left.conn.kind === "mysql" ? SchemaSyncDialog : PgSchemaSyncDialog;
  const [load, setLoad] = useState<Load>({ status: "loading" });
  // Bumped by the Reload button.
  const [reloads, setReloads] = useState(0);
  const [syncing, setSyncing] = useState(false);
  // The diff editor's left pane width: its split is not at 50% (the right pane also holds the
  // overview ruler), and the header's seam has to sit on it.
  const [split, setSplit] = useState<number | null>(null);

  // biome-ignore lint/correctness/useExhaustiveDependencies: `reloads` only re-triggers the fetch.
  useEffect(() => {
    let live = true;
    setLoad({ status: "loading" });
    Promise.all([loadDdl(left), loadDdl(right)]).then(
      ([l, r]) => live && setLoad({ status: "ready", left: l, right: r }),
      (e) => live && setLoad({ status: "error", error: toAppError(e) }),
    );
    return () => {
      live = false;
    };
  }, [
    left.conn.id,
    left.db,
    left.schema,
    left.table,
    right.conn.id,
    right.db,
    right.schema,
    right.table,
    reloads,
  ]);

  // Sides whose CREATE text stops short of the database, so "Identical" and the diff may hide a
  // difference past the cut.
  const cut =
    load.status === "ready"
      ? [
          { label: sideLabel(left), ...load.left },
          { label: sideLabel(right), ...load.right },
        ].filter((side) => side.total > side.shown)
      : [];

  return (
    <section className="diff-view" hidden={hidden}>
      {/* One label over each half of the diff, so A and B are named where they are shown. */}
      <header
        className="diff-header"
        style={
          split === null
            ? undefined
            : { gridTemplateColumns: `${split}px minmax(0, 1fr)` }
        }
      >
        <div className="diff-side">
          <b className="diff-mark">A</b>
          <span className="diff-name">{sideLabel(left)}</span>
        </div>
        <div className="diff-side">
          <b className="diff-mark">B</b>
          <span className="diff-name">{sideLabel(right)}</span>
          {load.status === "ready" &&
            cut.length === 0 &&
            load.left.ddl === load.right.ddl && (
              <span className="chip">{t("cmp.identical")}</span>
            )}
          <span className="spacer" />
          <button
            type="button"
            className="btn square"
            title={t("common.refresh")}
            aria-label={t("common.refresh")}
            disabled={load.status === "loading"}
            onClick={() => setReloads((n) => n + 1)}
          >
            <Icon name="refresh" />
          </button>
        </div>
        {/* On the seam, pointing into B: where diff tools put "copy to the right". The label makes
            it read as an action at a glance; the tooltip spells out the direction. */}
        <button
          type="button"
          className="diff-sync"
          style={{ left: split ?? "50%" }}
          title={t("menus.syncOpenHint")}
          onClick={() => setSyncing(true)}
        >
          <Icon name="push" />
          {t("menus.syncShort")}
        </button>
      </header>
      {load.status === "error" && <ErrorBox error={load.error} />}
      {load.status === "loading" && (
        <p className="placeholder">{t("common.loading")}</p>
      )}
      {load.status === "ready" && (
        <>
          {cut.map((side) => (
            <p
              key={side.label}
              className="my-note warn"
              style={{ padding: "6px 12px", margin: 0 }}
            >
              {t("cmp.cut", {
                side: side.label,
                shown: side.shown,
                total: side.total,
              })}
            </p>
          ))}
          <div className="diff-body">
            <DiffPane
              original={load.left.ddl}
              modified={load.right.ddl}
              theme={editorTheme(dark)}
              options={options}
              language={LANGUAGE[left.conn.kind]}
              onSplit={setSplit}
            />
          </div>
        </>
      )}
      {syncing && (
        <Sync
          left={left}
          right={right}
          leftLabel={sideLabel(left)}
          rightLabel={sideLabel(right)}
          host={host}
          onApplied={() => setReloads((n) => n + 1)}
          onClose={() => setSyncing(false)}
        />
      )}
    </section>
  );
}

/**
 * The two texts side by side, read-only. The DiffEditor makes the two models; the library would
 * dispose them before the editor, which Monaco reports as "TextModel got disposed before
 * DiffEditorWidget model got reset" on every reload. So it keeps them and they are disposed here
 * once the editor is gone.
 */
function DiffPane({
  original,
  modified,
  theme,
  options,
  language,
  onSplit,
}: {
  original: string;
  modified: string;
  theme: string;
  options: editor.IStandaloneEditorConstructionOptions;
  language: string;
  onSplit: (width: number) => void;
}) {
  const models = useRef<editor.IDiffEditorModel | null>(null);
  useEffect(
    () => () => {
      const m = models.current;
      // Deferred: the editor is disposed by its own cleanup in this same commit.
      setTimeout(() => {
        m?.original.dispose();
        m?.modified.dispose();
      });
    },
    [],
  );
  return (
    <DiffEditor
      original={original}
      modified={modified}
      language={language}
      theme={theme}
      keepCurrentOriginalModel
      keepCurrentModifiedModel
      onMount={(diff) => {
        models.current = diff.getModel();
        const left = diff.getOriginalEditor();
        const report = () => onSplit(left.getLayoutInfo().width);
        report();
        // Disposed with the editor.
        left.onDidLayoutChange(report);
      }}
      options={{
        ...options,
        readOnly: true,
        originalEditable: false,
        renderSideBySide: true,
        // Narrow windows would otherwise fall back to one inline column.
        useInlineViewWhenSpaceIsLimited: false,
      }}
    />
  );
}
