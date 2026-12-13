import { type ReactNode, useCallback } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { type TextKey, useT } from "../../../lib/i18n";
import type { PgRelationKind, PgTableDetails } from "../../../lib/types";
import { formatBytes } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { ExactCount, panelStyle, useLoad } from "../mysql/common";
import { fmtNumber } from "../mysql/format";
import {
  Columns,
  Constraints,
  Indexes,
  Partitions,
  Referrers,
  Triggers,
} from "./TableSections";

const KIND: Record<PgRelationKind, TextKey> = {
  table: "pgtable.kindTable",
  partitioned: "pgtable.kindPartitioned",
  view: "pgtable.kindView",
  matview: "pgtable.kindMatview",
  foreign: "pgtable.kindForeign",
};

/** What each kind of relation can have; a section that cannot apply is left out. */
const HAS: Record<
  PgRelationKind,
  {
    indexes: boolean;
    constraints: boolean;
    triggers: boolean;
    referencedBy: boolean;
  }
> = {
  table: {
    indexes: true,
    constraints: true,
    triggers: true,
    referencedBy: true,
  },
  partitioned: {
    indexes: true,
    constraints: true,
    triggers: true,
    referencedBy: true,
  },
  // A view takes INSTEAD OF triggers; only a table can be the target of a foreign key.
  view: {
    indexes: false,
    constraints: false,
    triggers: true,
    referencedBy: false,
  },
  matview: {
    indexes: true,
    constraints: false,
    triggers: false,
    referencedBy: false,
  },
  foreign: {
    indexes: false,
    constraints: true,
    triggers: true,
    referencedBy: false,
  },
};

/**
 * Table info of a table, view or materialized view: columns, indexes, constraints, triggers,
 * partitions, foreign keys pointing at it, sizes and the DDL. Read only.
 */
export function TablePanel({ conn, db, props, host, font }: PanelProps) {
  const t = useT();
  const schema = typeof props.schema === "string" ? props.schema : "";
  const table = typeof props.table === "string" ? props.table : "";
  const load = useCallback(
    () =>
      db && schema && table
        ? api.postgresTableDetails(conn.id, db, schema, table)
        : Promise.resolve(null),
    [conn.id, db, schema, table],
  );
  const { data, error, loading, reload } = useLoad(load);

  return (
    <div className="my-panel" style={panelStyle(font)}>
      <div className="my-head">
        <div className="my-bar">
          <span className="my-title">
            {schema}.{table}
          </span>
          {data && <span className="my-badge">{t(KIND[data.kind])}</span>}
          <span className="spacer" />
          <button
            type="button"
            className="btn compact ghost"
            disabled={!data}
            onClick={() => host.copy(data?.ddl ?? "", "DDL")}
          >
            {t("panels.table.copyDdl")}
          </button>
          <button
            type="button"
            className="btn compact ghost"
            disabled={loading}
            onClick={() => void reload()}
          >
            {t("common.refresh")}
          </button>
        </div>
      </div>
      {error && <ErrorBox error={error} />}
      {data && (
        <div className="my-body">
          <section className="my-section">
            <h3>{t("panels.table.summary")}</h3>
            <Summary
              data={data}
              count={
                <ExactCount
                  data={data}
                  count={
                    db
                      ? () => api.postgresCountRows(conn.id, db, schema, table)
                      : null
                  }
                  host={host}
                />
              }
            />
          </section>

          <section className="my-section">
            <h3>{t("panels.table.columnsHead", { n: data.columns.length })}</h3>
            <Columns columns={data.columns} />
          </section>

          {data.kind === "partitioned" && (
            <section className="my-section">
              <h3>
                {t("pgtable.partitionsHead", { n: data.partitions.length })}
              </h3>
              <Partitions data={data} partitions={data.partitions} />
              {data.partitionsTruncated && (
                <p className="my-note warn">
                  {t("pgtable.partitionsTruncated", {
                    n: data.partitions.length,
                  })}
                </p>
              )}
            </section>
          )}

          {HAS[data.kind].indexes && (
            <section className="my-section">
              <h3>
                {t("panels.table.indexesHead", { n: data.indexes.length })}
              </h3>
              <Indexes indexes={data.indexes} />
            </section>
          )}

          {HAS[data.kind].constraints && (
            <section className="my-section">
              <h3>
                {t("pgtable.constraintsHead", { n: data.constraints.length })}
              </h3>
              <Constraints constraints={data.constraints} />
            </section>
          )}

          {HAS[data.kind].triggers && (
            <section className="my-section">
              <h3>{t("pgtable.triggersHead", { n: data.triggers.length })}</h3>
              <Triggers triggers={data.triggers} />
            </section>
          )}

          {HAS[data.kind].referencedBy && (
            <section className="my-section">
              <h3>
                {t("panels.table.referencedByHead", {
                  n: data.referencedBy.length,
                })}
              </h3>
              <Referrers keys={data.referencedBy} />
              {data.referencedByTruncated && (
                <p className="my-note warn">
                  {t("pgtable.referrersTruncated", {
                    n: data.referencedBy.length,
                  })}
                </p>
              )}
            </section>
          )}

          <section className="my-section">
            <h3>DDL</h3>
            <pre className="my-pre">{data.ddl}</pre>
          </section>
        </div>
      )}
    </div>
  );
}

function Summary({ data, count }: { data: PgTableDetails; count: ReactNode }) {
  const t = useT();
  // Views and foreign tables hold no data of their own to size.
  const stored = data.kind !== "view" && data.kind !== "foreign";
  return (
    <dl className="my-kv">
      {stored && (
        <>
          <dt>{t("panels.table.rowsEstimate")}</dt>
          <dd>
            {fmtNumber(data.rowsEstimate)} {count}
          </dd>
          <dt>{t("panels.table.dataSize")}</dt>
          <dd>
            {data.tableBytes === null ? "–" : formatBytes(data.tableBytes)}
          </dd>
          <dt>{t("panels.table.indexSize")}</dt>
          <dd>
            {data.indexBytes === null ? "–" : formatBytes(data.indexBytes)}
          </dd>
        </>
      )}
      {!stored && (
        <>
          <dt>{t("panels.table.rowsEstimate")}</dt>
          <dd>{count}</dd>
        </>
      )}
      <dt>{t("pgtable.owner")}</dt>
      <dd>{data.owner}</dd>
      {data.partitionKey && (
        <>
          <dt>{t("pgtable.partitionKey")}</dt>
          <dd className="mono">{data.partitionKey}</dd>
        </>
      )}
      {data.partitionOf && (
        <>
          <dt>{t("pgtable.partitionOf")}</dt>
          <dd className="mono">
            {data.partitionOf.schema}.{data.partitionOf.table}{" "}
            {data.partitionOf.bound}
          </dd>
        </>
      )}
      {data.unlogged && (
        <>
          <dt>{t("pgtable.unlogged")}</dt>
          <dd>{t("panels.table.yes")}</dd>
        </>
      )}
      {data.comment && (
        <>
          <dt>{t("panels.table.comment")}</dt>
          <dd>{data.comment}</dd>
        </>
      )}
    </dl>
  );
}
