import { useCallback } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { locale, useT } from "../../../lib/i18n";
import { formatBytes } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { Card, PanelBar, useLoad } from "./common";

/** Names whose values are bytes; the rest are counts. */
const BYTES: Record<string, true> = {
  avgObjSize: true,
  dataSize: true,
  storageSize: true,
  indexSize: true,
  totalSize: true,
};

/** dbStats of a database. A collection's numbers are in Collection info. */
export function StatsPanel({ conn, db, active }: PanelProps) {
  const t = useT();
  const database = db ?? "";
  const load = useCallback(
    () => api.mongoDbStats(conn.id, database),
    [conn.id, database],
  );
  const { data, error, loading, reload } = useLoad(load, active, null);
  const format = (name: string, n: number) =>
    BYTES[name] ? formatBytes(n) : Math.round(n).toLocaleString(locale());

  return (
    <div className="mp">
      <PanelBar
        title={t("mongo.stats.title", { db: database })}
        loading={loading}
        onRefresh={reload}
      />
      <div className="mp-body">
        {error && <ErrorBox error={error} />}
        {data && (
          <div className="mp-cards">
            <Card
              title={t("mongo.stats.database")}
              rows={data.entries.map(([name, n]) => [
                t(`mongo.stats.${name as StatName}`),
                format(name, n),
              ])}
            />
          </div>
        )}
      </div>
    </div>
  );
}

/** The entries `dbStats` returns (db/mongo_tools.rs `db_stats`). */
type StatName =
  | "collections"
  | "views"
  | "objects"
  | "avgObjSize"
  | "dataSize"
  | "storageSize"
  | "indexes"
  | "indexSize"
  | "totalSize";
