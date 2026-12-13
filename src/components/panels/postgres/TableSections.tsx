import { type TextKey, useT } from "../../../lib/i18n";
import type {
  PgTableColumn,
  PgTableConstraint,
  PgTableDetails,
  PgTableIndex,
  PgTablePartition,
  PgTableReferrer,
  PgTableTrigger,
} from "../../../lib/types";
import { fmtNumber } from "../mysql/format";

const CONSTRAINT_KIND: Record<PgTableConstraint["kind"], TextKey> = {
  "primary key": "pgtable.kindPrimaryKey",
  unique: "pgtable.kindUnique",
  "foreign key": "pgtable.kindForeignKey",
  check: "pgtable.kindCheck",
  exclusion: "pgtable.kindExclusion",
};

const TRIGGER_STATE: Record<PgTableTrigger["enabled"], TextKey> = {
  enabled: "pgtable.enabled",
  disabled: "pgtable.disabled",
  replica: "pgtable.replica",
  always: "pgtable.always",
};

/** What a list with nothing in it shows instead of a table with no rows. */
function None({ text }: { text: string }) {
  return <p className="my-note">{text}</p>;
}

export function Columns({ columns }: { columns: PgTableColumn[] }) {
  const t = useT();
  const extra = (c: PgTableColumn) =>
    c.identity
      ? t(
          c.identity === "always"
            ? "pgtable.identityAlways"
            : "pgtable.identityByDefault",
        )
      : c.generated
        ? t("pgtable.generated", { expression: c.generated })
        : "";
  return (
    <table className="my-table">
      <thead>
        <tr>
          <th>{t("panels.table.colName")}</th>
          <th>{t("panels.table.colType")}</th>
          <th>{t("pgtable.colNotNull")}</th>
          <th>{t("panels.table.colDefault")}</th>
          <th>{t("panels.table.colExtra")}</th>
          <th>{t("panels.table.comment")}</th>
        </tr>
      </thead>
      <tbody>
        {columns.map((c) => (
          <tr key={c.name}>
            <td className="mono">
              {c.name}{" "}
              {c.primaryKey && (
                <span className="my-badge key">{t("pgtable.pk")}</span>
              )}
            </td>
            <td className="mono">{c.dataType}</td>
            <td>{c.notNull ? t("panels.table.yes") : t("panels.table.no")}</td>
            <td className="mono">{c.default}</td>
            <td>{extra(c)}</td>
            <td>{c.comment}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

export function Indexes({ indexes }: { indexes: PgTableIndex[] }) {
  const t = useT();
  if (indexes.length === 0) return <None text={t("panels.table.noIndexes")} />;
  return (
    <table className="my-table">
      <thead>
        <tr>
          <th>{t("panels.table.colName")}</th>
          <th>{t("panels.table.colUnique")}</th>
          <th>{t("pgtable.colMethod")}</th>
          <th>{t("panels.table.colColumns")}</th>
          <th>{t("pgtable.colWhere")}</th>
          <th>{t("panels.table.comment")}</th>
        </tr>
      </thead>
      <tbody>
        {indexes.map((i) => (
          <tr key={i.name}>
            <td className="mono">
              {i.name}{" "}
              {i.primary && (
                <span className="my-badge key">{t("pgtable.pk")}</span>
              )}{" "}
              {!i.valid && (
                <span className="my-badge warn">{t("pgtable.invalid")}</span>
              )}
            </td>
            <td>{i.unique ? t("panels.table.yes") : t("panels.table.no")}</td>
            <td>{i.method}</td>
            <td className="mono">
              {i.columns.join(", ")}
              {i.include.length > 0 && ` INCLUDE (${i.include.join(", ")})`}
            </td>
            <td className="mono">{i.predicate}</td>
            <td>{i.comment}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

export function Constraints({
  constraints,
}: {
  constraints: PgTableConstraint[];
}) {
  const t = useT();
  if (constraints.length === 0) {
    return <None text={t("pgtable.noConstraints")} />;
  }
  return (
    <table className="my-table">
      <thead>
        <tr>
          <th>{t("panels.table.colName")}</th>
          <th>{t("panels.table.colType")}</th>
          <th>{t("pgtable.colDefinition")}</th>
        </tr>
      </thead>
      <tbody>
        {constraints.map((c) => (
          <tr key={c.name}>
            <td className="mono">{c.name}</td>
            <td>{t(CONSTRAINT_KIND[c.kind])}</td>
            <td className="mono">{c.definition}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

export function Triggers({ triggers }: { triggers: PgTableTrigger[] }) {
  const t = useT();
  if (triggers.length === 0) return <None text={t("pgtable.noTriggers")} />;
  return (
    <table className="my-table">
      <thead>
        <tr>
          <th>{t("panels.table.colName")}</th>
          <th>{t("pgtable.colEnabled")}</th>
          <th>{t("pgtable.colDefinition")}</th>
        </tr>
      </thead>
      <tbody>
        {triggers.map((g) => (
          <tr key={g.name}>
            <td className="mono">{g.name}</td>
            <td>{t(TRIGGER_STATE[g.enabled])}</td>
            <td className="mono">{g.definition}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

export function Partitions({
  data,
  partitions,
}: {
  data: PgTableDetails;
  partitions: PgTablePartition[];
}) {
  const t = useT();
  if (partitions.length === 0) {
    return <None text={t("pgtable.noPartitions")} />;
  }
  return (
    <table className="my-table">
      <thead>
        <tr>
          <th>{t("panels.table.colName")}</th>
          <th>{t("pgtable.colBound")}</th>
          <th>{t("panels.table.rowsEstimate")}</th>
        </tr>
      </thead>
      <tbody>
        {partitions.map((p) => (
          <tr key={`${p.schema}.${p.name}`}>
            <td className="mono">
              {p.schema === data.schema ? p.name : `${p.schema}.${p.name}`}
              {p.partitioned && (
                <>
                  {" "}
                  <span className="my-badge">
                    {t("pgtable.kindPartitioned")}
                  </span>
                </>
              )}
            </td>
            <td className="mono">{p.bound}</td>
            <td>{fmtNumber(p.rowsEstimate)}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

export function Referrers({ keys }: { keys: PgTableReferrer[] }) {
  const t = useT();
  if (keys.length === 0) return <None text={t("panels.table.noReferrers")} />;
  return (
    <table className="my-table">
      <thead>
        <tr>
          <th>{t("panels.table.colName")}</th>
          <th>{t("panels.table.colTable")}</th>
          <th>{t("pgtable.colDefinition")}</th>
        </tr>
      </thead>
      <tbody>
        {keys.map((k) => (
          <tr key={`${k.schema}.${k.table}.${k.name}`}>
            <td className="mono">{k.name}</td>
            <td className="mono">
              {k.schema}.{k.table}
            </td>
            <td className="mono">{k.definition}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}
