import { useCallback, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { locale, useT } from "../../../lib/i18n";
import type { MongoStats } from "../../../lib/types";
import { formatBytes, toAppError } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { editValidation } from "../../menus/mongoActions";
import { PanelBar, Section, useLoad } from "./common";
import { IndexesSection } from "./IndexesSection";
import { DEFAULT_SAMPLE, SchemaSection } from "./SchemaSection";

const stat = (stats: MongoStats, name: string) =>
  stats.entries.find(([k]) => k === name)?.[1];

/** Collection info: summary, indexes, schema and validation rules of one collection. */
export function CollectionPanel({ conn, db, props, active, host }: PanelProps) {
  const t = useT();
  const collection = String(props.collection ?? "");
  const database = db ?? "";
  const [size, setSize] = useState(DEFAULT_SAMPLE);

  const loadSummary = useCallback(
    () => api.mongoCollectionStats(conn.id, database, collection),
    [conn.id, database, collection],
  );
  const loadIndexes = useCallback(
    () => api.mongoListIndexes(conn.id, database, collection),
    [conn.id, database, collection],
  );
  const loadSchema = useCallback(
    () => api.mongoSchemaAnalysis(conn.id, database, collection, size),
    [conn.id, database, collection, size],
  );
  const loadValidation = useCallback(
    () => api.mongoGetValidation(conn.id, database, collection),
    [conn.id, database, collection],
  );
  const summary = useLoad(loadSummary, active, null);
  const indexes = useLoad(loadIndexes, active, null);
  // A `$sample` is costly: analyze once the tab is first shown, then only on Refresh/Analyze.
  const [shown, setShown] = useState(active);
  if (active && !shown) setShown(true);
  const schema = useLoad(loadSchema, shown, null);
  const validation = useLoad(loadValidation, active, null);

  const refresh = () => {
    void summary.reload();
    void indexes.reload();
    void schema.reload();
    void validation.reload();
  };
  const analyze = (n: number) => {
    // The same size draws a new sample.
    if (n === size) void schema.reload();
    else setSize(n);
  };
  const edit = () =>
    editValidation(conn, database, collection, host)
      .then(() => validation.reload())
      .catch((e) => host.notify(toAppError(e).message, "error"));

  const stats = summary.data;
  const summaryRows: [string, string][] = stats
    ? [
        [t("mongo.coll.documents"), format(stat(stats, "count"))],
        [t("mongo.coll.dataSize"), bytes(stat(stats, "size"))],
        [t("mongo.coll.avgSize"), bytes(stat(stats, "avgObjSize"))],
        [t("mongo.coll.storage"), bytes(stat(stats, "storageSize"))],
        [
          t("mongo.coll.capped"),
          stats.capped ? t("mongo.coll.yes") : t("mongo.coll.no"),
        ],
        [
          t("mongo.coll.indexTotal", { n: format(stat(stats, "nindexes")) }),
          bytes(stat(stats, "totalIndexSize")),
        ],
      ]
    : [];
  const v = validation.data;

  return (
    <div className="mp">
      <PanelBar
        title={t("mongo.coll.title", { name: `${database}.${collection}` })}
        loading={false}
        onRefresh={refresh}
      />
      <div className="mp-body">
        <Section title={t("mongo.coll.summary")} loading={summary.loading}>
          {summary.error && <ErrorBox error={summary.error} />}
          {stats && (
            <dl className="mp-stats">
              {summaryRows.map(([label, value]) => (
                <div key={label}>
                  <dt>{label}</dt>
                  <dd>{value}</dd>
                </div>
              ))}
            </dl>
          )}
        </Section>
        <IndexesSection
          conn={conn}
          db={database}
          collection={collection}
          host={host}
          indexes={indexes}
          onChanged={() => {
            void indexes.reload();
            void summary.reload();
          }}
        />
        <SchemaSection schema={schema} onAnalyze={analyze} />
        <Section
          title={t("mongo.coll.validation")}
          loading={validation.loading}
          actions={
            <button type="button" className="btn compact ghost" onClick={edit}>
              {t("mongo.coll.validationEdit")}
            </button>
          }
        >
          {validation.error && <ErrorBox error={validation.error} />}
          {v && (
            <>
              <p className="mp-note">
                {t("mongo.coll.validationLevel")}: {v.level} ·{" "}
                {t("mongo.coll.validationAction")}: {v.action}
              </p>
              {v.validator.trim() === "{}" ? (
                <p className="mp-note">{t("mongo.coll.validationNone")}</p>
              ) : (
                <pre className="mp-pre">{v.validator}</pre>
              )}
            </>
          )}
        </Section>
      </div>
    </div>
  );
}

const format = (n: number | undefined) =>
  n === undefined ? "–" : Math.round(n).toLocaleString(locale());

const bytes = (n: number | undefined) =>
  n === undefined ? "–" : formatBytes(n);
