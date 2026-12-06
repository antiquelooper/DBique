import { useMemo, useState } from "react";
import { locale, useT } from "../../../lib/i18n";
import type { MongoSchema } from "../../../lib/types";
import { ErrorBox } from "../../Modal";
import { type Loaded, Section } from "./common";

export const DEFAULT_SAMPLE = 1000;
export const MAX_SAMPLE = 10000;

/** Nesting depth of a path: each dot and each array marker goes one level down. */
const depth = (path: string) => (path.match(/\.|\[\]/g) ?? []).length;

const percent = (n: number, of: number) =>
  of === 0 ? 0 : Math.round((n * 100) / of);

/** Field paths, types and how often they occur in a random sample; never values (shown in Collection info). */
export function SchemaSection({
  schema,
  onAnalyze,
}: {
  schema: Loaded<MongoSchema>;
  /** Samples again with this many documents. */
  onAnalyze: (size: number) => void;
}) {
  const t = useT();
  const { data, error, loading } = schema;
  const [draft, setDraft] = useState(String(DEFAULT_SAMPLE));
  const [filter, setFilter] = useState("");

  const analyze = () => {
    const n = Math.min(
      MAX_SAMPLE,
      Math.max(1, Math.floor(Number(draft)) || DEFAULT_SAMPLE),
    );
    setDraft(String(n));
    onAnalyze(n);
  };

  const shown = useMemo(() => {
    const needle = filter.trim().toLowerCase();
    return (data?.fields ?? []).filter(
      (f) => !needle || f.path.toLowerCase().includes(needle),
    );
  }, [data, filter]);

  return (
    <Section
      title={t("mongo.coll.schema")}
      loading={loading}
      actions={
        <>
          <label>
            {t("mongo.coll.sample")}
            <input
              type="number"
              min={1}
              max={MAX_SAMPLE}
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && analyze()}
            />
            {t("mongo.coll.sampleDocs")}
          </label>
          <button type="button" className="btn compact" onClick={analyze}>
            {t("mongo.coll.analyze")}
          </button>
          <input
            type="text"
            aria-label={t("mongo.coll.filterPaths")}
            placeholder={t("mongo.coll.filterPaths")}
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
          />
        </>
      }
    >
      {error && <ErrorBox error={error} />}
      {data && (
        <p className="mp-note">
          {data.sampled === 0
            ? t("mongo.coll.schemaEmpty")
            : t("mongo.coll.schemaBasis", {
                n: data.sampled.toLocaleString(locale()),
              })}
          {data.truncated && ` ${t("mongo.coll.schemaTruncated")}`}
        </p>
      )}
      {data && shown.length > 0 && (
        <table className="mp-table">
          <thead>
            <tr>
              <th>{t("mongo.coll.field")}</th>
              <th>{t("mongo.coll.types")}</th>
              <th>{t("mongo.coll.presentIn")}</th>
            </tr>
          </thead>
          <tbody>
            {shown.map((f) => {
              const share = percent(f.docs, data.sampled);
              return (
                <tr key={f.path}>
                  <td
                    className="mono nowrap"
                    title={f.path}
                    style={{ paddingLeft: 10 + depth(f.path) * 16 }}
                  >
                    {f.path.slice(f.path.lastIndexOf(".") + 1)}
                  </td>
                  <td>
                    {f.types.map(([type, n]) => (
                      <span key={type} className="mp-chip accent">
                        {type} {percent(n, data.sampled)}%
                      </span>
                    ))}
                  </td>
                  <td className="num">
                    <span className="mp-share">
                      <span style={{ width: `${share}%` }} />
                    </span>
                    {share}%
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
    </Section>
  );
}
