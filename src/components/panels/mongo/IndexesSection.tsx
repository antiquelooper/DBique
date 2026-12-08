import { api } from "../../../lib/api";
import type { Host } from "../../../lib/host";
import { t, useT } from "../../../lib/i18n";
import { confirmAction, confirmProduction } from "../../../lib/protect";
import type { Connection, MongoIndex } from "../../../lib/types";
import { formatBytes, toAppError } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { oneLine } from "../../menus/mongoQuery";
import { type Loaded, Section } from "./common";

/** Properties of an index as chips: the ones that change what it does. */
function flags(ix: MongoIndex): { text: string; title?: string }[] {
  const out: { text: string; title?: string }[] = [];
  if (ix.unique) out.push({ text: t("mongo.coll.ixUnique") });
  if (ix.sparse) out.push({ text: t("mongo.coll.ixSparse") });
  if (ix.ttlSeconds !== null) {
    out.push({ text: t("mongo.coll.ixTtl", { n: ix.ttlSeconds }) });
  }
  if (ix.partialFilter) {
    out.push({
      text: t("mongo.coll.ixPartial"),
      title: oneLine(ix.partialFilter),
    });
  }
  if (ix.hidden) out.push({ text: t("mongo.coll.ixHidden") });
  return out;
}

/** Number fields of a prompt: blank is null. */
function optionalNumber(text: string): number | null {
  const value = text.trim();
  if (!value) return null;
  const n = Number(value);
  if (!Number.isInteger(n) || n < 0) throw new Error(t("mongo.coll.ixTtlBad"));
  return n;
}

/** Index list, create and drop (shown in Collection info). */
export function IndexesSection({
  conn,
  db,
  collection,
  host,
  indexes,
  onChanged,
}: {
  conn: Connection;
  db: string;
  collection: string;
  host: Host;
  indexes: Loaded<MongoIndex[]>;
  /** An index was created or dropped: the list and whatever else counts indexes reload. */
  onChanged: () => void;
}) {
  const t = useT();
  const { data, error, loading } = indexes;
  const fail = (e: unknown) => host.notify(toAppError(e).message, "error");

  const create = async () => {
    const v = await host.prompt({
      title: t("mongo.coll.ixCreateTitle", { name: collection }),
      fields: [
        {
          name: "keys",
          label: t("mongo.coll.ixKeys"),
          type: "textarea",
          placeholder: '{"email": 1}   or   {"userId": 1, "createdAt": -1}',
          required: true,
        },
        {
          name: "name",
          label: t("mongo.coll.ixName"),
          placeholder: t("mongo.coll.ixNameHint"),
        },
        { name: "unique", label: t("mongo.coll.ixUnique"), type: "checkbox" },
        { name: "sparse", label: t("mongo.coll.ixSparse"), type: "checkbox" },
        {
          name: "ttl",
          label: t("mongo.coll.ixTtlLabel"),
          type: "number",
          placeholder: t("mongo.coll.ixTtlHint"),
        },
        {
          name: "partial",
          label: t("mongo.coll.ixPartialLabel"),
          type: "textarea",
          placeholder: '{"active": true}',
        },
      ],
      submitLabel: t("mongo.coll.ixCreate"),
    });
    if (!v) return;
    const what = t("conn.write.createIndex", { name: `${db}.${collection}` });
    if (!(await confirmProduction(host, conn, what))) return;
    try {
      const name = await api.mongoCreateIndex(conn.id, db, collection, {
        keys: v.keys,
        name: v.name.trim() || null,
        unique: v.unique === "true",
        sparse: v.sparse === "true",
        ttlSeconds: optionalNumber(v.ttl),
        partialFilter: v.partial.trim() || null,
      });
      host.notify(t("mongo.coll.ixCreated", { name }));
      onChanged();
    } catch (e) {
      fail(e);
    }
  };

  const drop = async (ix: MongoIndex) => {
    const ok = await confirmAction(host, conn, {
      title: t("mongo.coll.ixDropTitle"),
      message: t("mongo.coll.ixDropText", { name: ix.name, collection }),
      confirmLabel: t("mongo.coll.ixDropTitle"),
    });
    if (!ok) return;
    try {
      await api.mongoDropIndex(conn.id, db, collection, ix.name);
      host.notify(t("mongo.coll.ixDropped", { name: ix.name }));
      onChanged();
    } catch (e) {
      fail(e);
    }
  };

  return (
    <Section
      title={t("mongo.coll.indexes")}
      loading={loading}
      actions={
        <button type="button" className="btn compact primary" onClick={create}>
          {t("mongo.coll.ixCreateButton")}
        </button>
      }
    >
      {error && <ErrorBox error={error} />}
      {data && (
        <table className="mp-table">
          <thead>
            <tr>
              <th>{t("mongo.coll.ixName")}</th>
              <th>{t("mongo.coll.ixKeysColumn")}</th>
              <th>{t("mongo.coll.ixProps")}</th>
              <th className="num">{t("mongo.coll.ixSize")}</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {data.map((ix) => (
              <tr key={ix.name}>
                <td className="wrap">{ix.name}</td>
                <td className="mono wrap">{oneLine(ix.keys)}</td>
                <td>
                  {flags(ix).map((f) => (
                    <span
                      key={f.text}
                      className="mp-chip accent"
                      title={f.title}
                    >
                      {f.text}
                    </span>
                  ))}
                </td>
                <td className="num">
                  {ix.sizeBytes === null ? "–" : formatBytes(ix.sizeBytes)}
                </td>
                <td className="actions">
                  <button
                    type="button"
                    className="btn compact danger"
                    disabled={ix.name === "_id_"}
                    title={
                      ix.name === "_id_" ? t("mongo.coll.ixIdFixed") : undefined
                    }
                    onClick={() => drop(ix)}
                  >
                    {t("mongo.coll.ixDropButton")}
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </Section>
  );
}
