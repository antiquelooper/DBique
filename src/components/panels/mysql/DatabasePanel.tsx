import { type KeyboardEvent, useCallback, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { type TextKey, t, useT } from "../../../lib/i18n";
import type { DatabaseInfo, MysqlDbTable } from "../../../lib/types";
import { formatBytes, starterQuery } from "../../../lib/util";
import { ErrorBox } from "../../Modal";
import { Card, panelStyle, SearchBox, useLoad } from "./common";
import { fmtNumber } from "./format";

type SortKey = keyof MysqlDbTable;

const TABLE_COLUMNS: { key: SortKey; label: TextKey; num?: boolean }[] = [
  { key: "name", label: "panels.table.colName" },
  { key: "engine", label: "panels.table.engine" },
  { key: "rows", label: "panels.table.rowsEstimate", num: true },
  { key: "dataBytes", label: "panels.db.colData", num: true },
  { key: "indexBytes", label: "panels.db.colIndex", num: true },
  { key: "collation", label: "panels.table.collation" },
  { key: "updated", label: "panels.table.updated" },
  { key: "comment", label: "panels.table.comment" },
];

/** Missing values sort last in either direction. */
function byKey(key: SortKey, dir: 1 | -1) {
  return (a: MysqlDbTable, b: MysqlDbTable) => {
    const x = a[key];
    const y = b[key];
    const xEmpty = x === null || x === "";
    const yEmpty = y === null || y === "";
    if (xEmpty || yEmpty) return Number(xEmpty) - Number(yEmpty);
    const order =
      typeof x === "number" && typeof y === "number"
        ? x - y
        : String(x).localeCompare(String(y), undefined, {
            sensitivity: "base",
            numeric: true,
          });
    return order * dir;
  };
}

/** The summary as one line, for Copy summary. */
function summaryText(i: DatabaseInfo): string {
  const count = (n: number, one: TextKey, many: TextKey) =>
    t(n === 1 ? one : many, { n: fmtNumber(n) });
  return t("panels.db.summaryLine", {
    name: i.name,
    tables: count(i.tables, "panels.db.tablesOne", "panels.db.tablesMany"),
    views: count(i.views, "panels.db.viewsOne", "panels.db.viewsMany"),
    size: formatBytes(i.dataBytes + i.indexBytes),
    data: formatBytes(i.dataBytes),
    index: formatBytes(i.indexBytes),
    rows: fmtNumber(i.rows),
    charset: i.charset,
    collation: i.collation,
  });
}

/** Database info: totals, the tables (sortable) and the other objects of one database. */
export function DatabasePanel({ conn, db, host, font }: PanelProps) {
  const t = useT();
  const load = useCallback(
    () => (db ? api.mysqlDatabaseInfo(conn.id, db) : Promise.resolve(null)),
    [conn.id, db],
  );
  const { data, error, loading, reload } = useLoad(load);
  const [sort, setSort] = useState<{ key: SortKey; dir: 1 | -1 }>({
    key: "name",
    dir: 1,
  });
  const [search, setSearch] = useState("");

  const open = (name: string) =>
    db &&
    host.runQuery(
      conn.id,
      starterQuery("mysql", {
        name,
        path: [db, name],
        kind: "table",
        leaf: true,
        meta: null,
      }),
      { db, title: name },
    );
  const openOnKey = (name: string) => (e: KeyboardEvent) => {
    if (e.key === "Enter") open(name);
  };

  const needle = search.trim().toLowerCase();
  const tables = (data?.tableList ?? [])
    .filter(
      (t) =>
        !needle ||
        t.name.toLowerCase().includes(needle) ||
        t.comment.toLowerCase().includes(needle),
    )
    .sort(byKey(sort.key, sort.dir));

  return (
    <div className="my-panel" style={panelStyle(font)}>
      <div className="my-bar">
        <span className="my-title">{db}</span>
        <span className="my-badge">{t("panels.db.badge")}</span>
        <span className="spacer" />
        <button
          type="button"
          className="btn compact ghost"
          disabled={!data}
          onClick={() =>
            data && host.copy(summaryText(data), t("panels.db.summaryWhat"))
          }
        >
          {t("panels.db.copySummary")}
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
      {error && <ErrorBox error={error} />}
      {data && (
        <div className="my-body">
          <div className="my-cards">
            <Card label={t("panels.db.cardTables")}>
              {fmtNumber(data.tables)}
            </Card>
            <Card label={t("panels.db.cardViews")}>
              {fmtNumber(data.views)}
            </Card>
            <Card
              label={t("panels.db.cardSize")}
              sub={t("panels.db.cardSizeSub", {
                data: formatBytes(data.dataBytes),
                index: formatBytes(data.indexBytes),
              })}
            >
              {formatBytes(data.dataBytes + data.indexBytes)}
            </Card>
            <Card label={t("panels.table.rowsEstimate")}>
              {fmtNumber(data.rows)}
            </Card>
            <Card label={t("panels.db.cardCharset")} sub={data.collation}>
              {data.charset}
            </Card>
          </div>
          {data.truncated && (
            <p className="my-note warn">{t("panels.db.truncated")}</p>
          )}

          <section className="my-section">
            <h3>{t("panels.db.tablesHead", { n: fmtNumber(data.tables) })}</h3>
            <div className="my-bar-inline">
              <SearchBox
                value={search}
                onChange={setSearch}
                label={t("panels.db.searchTables")}
              />
            </div>
            <table className="my-table">
              <thead>
                <tr>
                  {TABLE_COLUMNS.map((c) => (
                    <th
                      key={c.key}
                      className={c.num ? "num" : undefined}
                      aria-sort={
                        sort.key !== c.key
                          ? undefined
                          : sort.dir === 1
                            ? "ascending"
                            : "descending"
                      }
                    >
                      <button
                        type="button"
                        className="my-sort"
                        onClick={() =>
                          setSort((s) => ({
                            key: c.key,
                            dir: s.key === c.key && s.dir === 1 ? -1 : 1,
                          }))
                        }
                      >
                        {t(c.label)}
                        {sort.key === c.key && (sort.dir === 1 ? " ▲" : " ▼")}
                      </button>
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {tables.map((row) => (
                  <tr
                    key={row.name}
                    className="my-open"
                    title={t("panels.db.openTable")}
                    tabIndex={0}
                    onDoubleClick={() => open(row.name)}
                    onKeyDown={openOnKey(row.name)}
                  >
                    <td className="mono">{row.name}</td>
                    <td>{row.engine ?? "–"}</td>
                    <td className="num">{fmtNumber(row.rows)}</td>
                    <td className="num">{formatBytes(row.dataBytes)}</td>
                    <td className="num">{formatBytes(row.indexBytes)}</td>
                    <td>{row.collation ?? "–"}</td>
                    <td>{row.updated ?? "–"}</td>
                    <td>{row.comment}</td>
                  </tr>
                ))}
                {tables.length === 0 && (
                  <tr>
                    <td className="empty" colSpan={TABLE_COLUMNS.length}>
                      {needle
                        ? t("panels.db.noMatch")
                        : t("panels.db.noTables")}
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </section>

          <section className="my-section">
            <h3>{t("panels.db.viewsHead", { n: fmtNumber(data.views) })}</h3>
            {data.viewNames.length === 0 ? (
              <p className="my-note">{t("panels.db.noViews")}</p>
            ) : (
              <table className="my-table">
                <tbody>
                  {data.viewNames.map((v) => (
                    <tr
                      key={v}
                      className="my-open"
                      title={t("panels.db.openView")}
                      tabIndex={0}
                      onDoubleClick={() => open(v)}
                      onKeyDown={openOnKey(v)}
                    >
                      <td className="mono">{v}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>

          <section className="my-section">
            <h3>{t("panels.db.triggersHead", { n: data.triggers.length })}</h3>
            {data.triggers.length === 0 ? (
              <p className="my-note">{t("panels.db.noTriggers")}</p>
            ) : (
              <table className="my-table">
                <thead>
                  <tr>
                    <th>{t("panels.table.colName")}</th>
                    <th>{t("panels.table.colTable")}</th>
                    <th>{t("panels.db.colWhen")}</th>
                  </tr>
                </thead>
                <tbody>
                  {data.triggers.map((t) => (
                    <tr key={t.name}>
                      <td className="mono">{t.name}</td>
                      <td className="mono">{t.table}</td>
                      <td>
                        {t.timing} {t.event}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>

          <section className="my-section">
            <h3>{t("panels.db.routinesHead", { n: data.routines.length })}</h3>
            {data.routines.length === 0 ? (
              <p className="my-note">{t("panels.db.noRoutines")}</p>
            ) : (
              <table className="my-table">
                <thead>
                  <tr>
                    <th>{t("panels.table.colName")}</th>
                    <th>{t("panels.edit.kind")}</th>
                  </tr>
                </thead>
                <tbody>
                  {data.routines.map((r) => (
                    <tr key={`${r.kind}.${r.name}`}>
                      <td className="mono">{r.name}</td>
                      <td>{r.kind.toLowerCase()}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>

          <section className="my-section">
            <h3>{t("panels.db.eventsHead", { n: data.events.length })}</h3>
            {data.events.length === 0 ? (
              <p className="my-note">{t("panels.db.noEvents")}</p>
            ) : (
              <table className="my-table">
                <thead>
                  <tr>
                    <th>{t("panels.table.colName")}</th>
                    <th>{t("panels.db.colStatus")}</th>
                    <th>{t("panels.db.colSchedule")}</th>
                  </tr>
                </thead>
                <tbody>
                  {data.events.map((e) => (
                    <tr key={e.name}>
                      <td className="mono">{e.name}</td>
                      <td>{e.status}</td>
                      <td>{e.schedule}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>
        </div>
      )}
    </div>
  );
}
