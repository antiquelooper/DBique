import { useCallback, useEffect, useMemo, useState } from "react";
import { api } from "../../../lib/api";
import type { Host } from "../../../lib/host";
import { locale, type TextKey, useT } from "../../../lib/i18n";
import { confirmProduction } from "../../../lib/protect";
import type {
  AppError,
  Connection,
  KeyEdit,
  KeyInfo,
  KeyItem,
  KeyPage,
} from "../../../lib/types";
import { starterQuery, toAppError } from "../../../lib/util";
import { ContextMenu, type MenuEntry } from "../../ContextMenu";
import { Icon, IconButton, KeyType } from "../../Icon";
import { ConfirmDialog, ErrorBox } from "../../Modal";
import { rowMenu } from "../../menus/redisRow";
import { prettyJson, RowDialog, ValueDialog } from "./RedisKeyDialogs";

/** Rows per request. */
const PAGE = 200;
/** The backend's cap for one request (`db::ROW_LIMIT`). */
const MAX_ROWS = 1000;
/** Types whose search runs in the server's SCAN (MATCH); the others filter the loaded rows. */
const SCANNED = ["hash", "set", "zset"];

interface Column {
  label: TextKey;
  get: (row: KeyItem) => string;
  numeric?: boolean;
}

const VALUE: Column = { label: "results.value", get: (r) => r.value };
const MEMBER: Column = { label: "rkey.member", get: (r) => r.value };
const COLUMNS: Record<string, Column[]> = {
  hash: [{ label: "rkey.field", get: (r) => r.key ?? "" }, VALUE],
  list: [VALUE],
  set: [MEMBER],
  zset: [
    MEMBER,
    { label: "rkey.score", get: (r) => r.score ?? "", numeric: true },
  ],
  stream: [{ label: "rkey.fields", get: (r) => r.value }],
};

const ROW_NOUN: Record<string, TextKey> = {
  hash: "rkey.nounField",
  list: "rkey.nounElement",
  set: "rkey.nounMember",
  zset: "rkey.nounMember",
  stream: "rkey.nounEntry",
};

const natural = new Intl.Collator(undefined, { numeric: true });
/** Redis prints infinite scores as "inf" and "-inf". */
const scoreOf = (s: string) =>
  s.endsWith("inf") ? (s.startsWith("-") ? -Infinity : Infinity) : Number(s);
/** Unique within a page: field, index, member or entry id. */
const rowId = (row: KeyItem) => row.key ?? row.value;
/** The table shows the start of long values; the view dialog shows them whole. */
const clip = (s: string) => (s.length > 300 ? `${s.slice(0, 300)}…` : s);
const ttlText = (ms: number) => (ms < 0 ? "-1" : String(Math.ceil(ms / 1000)));
const formatSize = (bytes: number) =>
  bytes < 1024
    ? `${bytes} B`
    : bytes < 1 << 20
      ? `${(bytes / 1024).toFixed(1)} KiB`
      : `${(bytes / (1 << 20)).toFixed(1)} MiB`;

function removeOp(type: string, row: KeyItem): KeyEdit {
  switch (type) {
    case "hash":
      return { op: "hashDel", field: row.key ?? "" };
    case "list":
      return { op: "listRem", index: Number(row.key), value: row.value };
    case "set":
      return { op: "setRem", member: row.value };
    case "zset":
      return { op: "zsetRem", member: row.value };
    default:
      return { op: "streamDel", id: row.key ?? "" };
  }
}

type Dialog =
  | { type: "row"; row: KeyItem | null }
  | { type: "view"; row: KeyItem }
  | {
      type: "confirm";
      title: string;
      message: string;
      run: () => Promise<void>;
    };

/** A Redis key's tab: type, name, TTL and its value as a table or text. */
export function RedisKeyView({
  conn,
  db,
  keyName,
  hidden,
  preview,
  onKeep,
  onRenamed,
  onDeleted,
  onKeysChanged,
  host,
}: {
  conn: Connection;
  db: string;
  keyName: string;
  hidden: boolean;
  /** A preview tab: the next key opened as a preview replaces it. */
  preview: boolean;
  /** Makes a preview tab a normal one; called after every edit and by the Keep open button. */
  onKeep: () => void;
  onRenamed: (to: string) => void;
  onDeleted: () => void;
  /** A key vanished with its last element. */
  onKeysChanged: () => void;
  /** For row menus. */
  host: Host;
}) {
  const tr = useT();
  const [info, setInfo] = useState<KeyInfo | null>(null);
  const [rows, setRows] = useState<KeyItem[]>([]);
  const [page, setPage] = useState<KeyPage | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);
  // A new object reloads; `count` keeps as many rows as were loaded before.
  const [request, setRequest] = useState({ count: PAGE });
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState("");
  const [sort, setSort] = useState<{ column: number; desc: boolean } | null>(
    null,
  );
  const [name, setName] = useState(keyName);
  const [ttl, setTtl] = useState("");
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [menu, setMenu] = useState<{
    x: number;
    y: number;
    items: MenuEntry[];
  } | null>(null);
  const closeMenu = useCallback(() => setMenu(null), []);

  const type = info?.type ?? "";
  const scanned = SCANNED.includes(type);
  const scanFilter = scanned && filter ? filter : null;

  useEffect(() => {
    let live = true;
    Promise.all([
      api.redisKeyInfo(conn.id, db, keyName),
      api.redisKeyPage(conn.id, db, keyName, "0", request.count, scanFilter),
    ]).then(
      ([info, page]) => {
        if (!live) return;
        setInfo(info);
        setTtl(ttlText(info.ttlMs));
        setRows(page.items);
        setPage(page);
        setError(null);
      },
      (e) => {
        if (!live) return;
        setError(toAppError(e));
        setInfo(null);
        setRows([]);
        setPage(null);
      },
    );
    return () => {
      live = false;
    };
  }, [conn.id, db, keyName, request, scanFilter]);

  const reload = () =>
    setRequest({ count: Math.min(Math.max(rows.length, PAGE), MAX_ROWS) });
  const edit = async (change: KeyEdit) => {
    await api.redisKeyEdit(conn.id, db, keyName, change);
    onKeep();
    reload();
  };
  /** `edit` after a production connection asks; false when the user declines. */
  const write = async (change: KeyEdit, what: TextKey) => {
    const ok = await confirmProduction(host, conn, tr(what, { key: keyName }));
    if (ok) await edit(change);
    return ok;
  };
  /** Header actions show their errors above the value. */
  const act = async (run: () => Promise<void>) => {
    setError(null);
    try {
      await run();
    } catch (e) {
      setError(toAppError(e));
    }
  };

  const rename = () => {
    const to = name;
    if (!to || to === keyName) return;
    act(async () => {
      const what = tr("conn.write.renameKey", { from: keyName, to });
      if (!(await confirmProduction(host, conn, what))) return;
      await api.redisKeyEdit(conn.id, db, keyName, { op: "rename", to });
      onRenamed(to);
    });
  };
  const applyTtl = () => {
    const seconds = Number(ttl);
    if (!Number.isInteger(seconds) || (seconds <= 0 && seconds !== -1)) {
      setError({
        kind: "invalid",
        message: tr("rkey.ttlBad"),
      });
      return;
    }
    act(async () => {
      await write(
        seconds === -1
          ? { op: "persist" }
          : { op: "expire", ttlMs: seconds * 1000 },
        "conn.write.keyTtl",
      );
    });
  };
  const loadMore = async () => {
    if (!page) return;
    setBusy(true);
    try {
      const next = await api.redisKeyPage(
        conn.id,
        db,
        keyName,
        page.cursor,
        PAGE,
        scanFilter,
      );
      // SCAN may return an element twice; keep the first.
      setRows((loaded) => {
        const seen = new Set(loaded.map(rowId));
        return [...loaded, ...next.items.filter((r) => !seen.has(rowId(r)))];
      });
      setPage(next);
    } catch (e) {
      setError(toAppError(e));
    }
    setBusy(false);
  };

  const columns = COLUMNS[type] ?? [];
  let shown = rows.map((row, i) => ({ row, n: i + 1 }));
  if (filter && !scanned) {
    const needle = filter.toLowerCase();
    shown = shown.filter(
      ({ row }) =>
        row.value.toLowerCase().includes(needle) ||
        row.key?.toLowerCase().includes(needle),
    );
  }
  if (sort) {
    const { get, numeric } = columns[sort.column];
    shown.sort((a, b) => {
      const [x, y] = [get(a.row), get(b.row)];
      const order = numeric
        ? scoreOf(x) - scoreOf(y) || 0
        : natural.compare(x, y);
      return sort.desc ? -order : order;
    });
  }
  const sortBy = (column: number) =>
    setSort((s) =>
      s?.column !== column
        ? { column, desc: false }
        : s.desc
          ? null
          : { column, desc: true },
    );

  const removeRow = (row: KeyItem) =>
    setDialog({
      type: "confirm",
      title: tr("rkey.deleteRow"),
      message: tr("rkey.deleteRowText", {
        noun: tr(ROW_NOUN[type]),
        name: clip(type === "list" ? row.value : rowId(row)),
        key: keyName,
      }),
      run: async () => {
        await edit(removeOp(type, row));
        // Redis drops a collection with its last element.
        if (info?.size === 1) onKeysChanged();
      },
    });
  const ttlChanged = info !== null && ttl !== ttlText(info.ttlMs);

  return (
    <section className="key-view" hidden={hidden} aria-label={keyName}>
      <header className="key-header">
        <div className="key-field grow">
          <span className="key-field-label">
            <KeyType type={info?.type ?? null} long />
          </span>
          <input
            type="text"
            aria-label={tr("rkey.keyName")}
            spellCheck={false}
            value={name}
            onChange={(e) => setName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") rename();
            }}
          />
          <IconButton
            icon="check"
            label={tr("rkey.renameTip")}
            disabled={!name || name === keyName}
            onClick={rename}
          />
        </div>
        <div className="key-field">
          <span className="key-field-label">TTL</span>
          <input
            type="number"
            className="ttl"
            aria-label={tr("rkey.ttlAria")}
            title={tr("rkey.ttlTitle")}
            disabled={!info}
            value={ttl}
            onChange={(e) => setTtl(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && ttlChanged) applyTtl();
            }}
          />
          <IconButton
            icon="undo"
            label={tr("rkey.ttlReset")}
            disabled={!ttlChanged}
            onClick={() => info && setTtl(ttlText(info.ttlMs))}
          />
          <IconButton
            icon="check"
            label={tr("rkey.ttlApply")}
            disabled={!ttlChanged}
            onClick={applyTtl}
          />
        </div>
        <button
          type="button"
          className="btn square danger"
          title={tr("rdmenu.deleteKeyTitle")}
          aria-label={tr("rdmenu.deleteKeyTitle")}
          onClick={() =>
            setDialog({
              type: "confirm",
              title: tr("rdmenu.deleteKeyTitle"),
              message: tr("rdmenu.deleteKeyText", { key: keyName, db }),
              run: async () => {
                await api.redisKeyEdit(conn.id, db, keyName, { op: "delete" });
                onDeleted();
              },
            })
          }
        >
          <Icon name="trash" />
        </button>
        <button
          type="button"
          className="btn square"
          title={tr("common.refresh")}
          aria-label={tr("common.refresh")}
          onClick={reload}
        >
          <Icon name="refresh" />
        </button>
        <button
          type="button"
          className="btn square primary"
          title={tr("rediscli.showCommandTip")}
          aria-label={tr("rediscli.showCommand")}
          disabled={!info}
          onClick={() =>
            host.copy(
              starterQuery("redis", {
                name: keyName,
                path: [db, keyName],
                kind: "key",
                leaf: true,
                meta: type,
              }),
              tr("rediscli.commandCopied"),
            )
          }
        >
          <Icon name="code" />
        </button>
        <button
          type="button"
          className="btn square"
          title={tr("rdmenu.reveal")}
          aria-label={tr("rdmenu.reveal")}
          onClick={() => host.revealKey(conn.id, db, keyName)}
        >
          <Icon name="locate" />
        </button>
        {preview && (
          <button
            type="button"
            className="btn square"
            title={tr("rkey.keepTip")}
            aria-label={tr("rkey.keepAria")}
            onClick={onKeep}
          >
            <Icon name="pin" />
          </button>
        )}
      </header>

      {error && <ErrorBox error={error} />}
      {!info || !page ? (
        !error && <p className="placeholder">{tr("common.loading")}</p>
      ) : !COLUMNS[type] ? (
        <ValueEditor
          info={info}
          item={page.items[0]}
          truncated={page.truncated}
          onSave={(value) =>
            write(
              type === "ReJSON-RL"
                ? { op: "jsonSet", value }
                : { op: "stringSet", value },
              "conn.write.keyValue",
            )
          }
        />
      ) : (
        <div className="key-body">
          <div className="key-bar">
            <button
              type="button"
              className="btn primary"
              onClick={() => setDialog({ type: "row", row: null })}
            >
              <Icon name="plus" />
              {tr("rkey.addRow")}
            </button>
          </div>
          <table className="key-table">
            <thead>
              <tr>
                <th className="key-id">
                  {tr(type === "list" ? "rkey.indexTotal" : "rkey.idTotal", {
                    n: info.size?.toLocaleString(locale()) ?? "–",
                  })}
                </th>
                {columns.map((c, i) => (
                  <th
                    key={c.label}
                    aria-sort={
                      sort?.column !== i
                        ? "none"
                        : sort.desc
                          ? "descending"
                          : "ascending"
                    }
                  >
                    <button
                      type="button"
                      className="sort"
                      onClick={() => sortBy(i)}
                    >
                      {tr(c.label)}
                    </button>
                  </th>
                ))}
                <th className="key-actions">
                  <input
                    type="text"
                    aria-label={tr("rkey.searchAria")}
                    placeholder={tr("rkey.searchPlaceholder")}
                    title={tr(
                      scanned ? "rkey.searchScanTip" : "rkey.searchLoadedTip",
                    )}
                    spellCheck={false}
                    value={search}
                    onChange={(e) => setSearch(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") setFilter(search.trim());
                      else if (e.key === "Escape") {
                        setSearch("");
                        setFilter("");
                      }
                    }}
                  />
                </th>
              </tr>
            </thead>
            <tbody>
              {shown.map(({ row, n }) => {
                const locked = row.binary ? tr("rkey.binaryLocked") : null;
                return (
                  <tr
                    key={rowId(row)}
                    onContextMenu={(e) => {
                      e.preventDefault();
                      setMenu({
                        x: e.clientX,
                        y: e.clientY,
                        items: rowMenu({
                          conn,
                          db,
                          keyName,
                          type,
                          row,
                          host,
                          onEdit: () => setDialog({ type: "row", row }),
                          onDelete: () => removeRow(row),
                        }),
                      });
                    }}
                  >
                    <td className="key-id">
                      {type === "list" || type === "stream" ? row.key : n}
                    </td>
                    {columns.map((c) => (
                      <td key={c.label}>{clip(c.get(row))}</td>
                    ))}
                    <td className="key-actions">
                      <IconButton
                        icon="eye"
                        label={tr("rkey.viewWhole")}
                        onClick={() => setDialog({ type: "view", row })}
                      />
                      <IconButton
                        icon="edit"
                        label={
                          locked ??
                          (type === "stream"
                            ? tr("rkey.streamLocked")
                            : tr("rkey.edit"))
                        }
                        disabled={!!locked || type === "stream"}
                        onClick={() => setDialog({ type: "row", row })}
                      />
                      <IconButton
                        icon="trash"
                        label={locked ?? tr("menus.deleteBtn")}
                        disabled={!!locked}
                        onClick={() => removeRow(row)}
                      />
                      <IconButton
                        icon="copy"
                        label={tr("rkey.copyValue")}
                        onClick={() => navigator.clipboard.writeText(row.value)}
                      />
                    </td>
                  </tr>
                );
              })}
              {shown.length === 0 && (
                <tr>
                  <td className="key-empty" colSpan={columns.length + 2}>
                    {filter ? tr("rkey.noMatch") : tr("rkey.empty")}
                  </td>
                </tr>
              )}
            </tbody>
          </table>
          {!page.done && (
            <div className="key-more">
              <button
                type="button"
                className="btn"
                disabled={busy}
                onClick={loadMore}
              >
                {busy ? tr("common.loading") : tr("rediscli.loadMore")}
              </button>
              <span className="muted">
                {tr("rkey.loaded", {
                  n: rows.length.toLocaleString(locale()),
                  total: info.size?.toLocaleString(locale()) ?? "–",
                })}
              </span>
            </div>
          )}
        </div>
      )}

      {dialog?.type === "row" && (
        <RowDialog
          type={type}
          row={dialog.row}
          onClose={() => setDialog(null)}
          onSave={(change) => write(change, "conn.write.keyValue")}
        />
      )}
      {dialog?.type === "view" && (
        <ValueDialog
          title={
            dialog.row.key ??
            (type === "zset" ? tr("rkey.member") : tr("results.value"))
          }
          value={dialog.row.value}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog?.type === "confirm" && (
        <ConfirmDialog
          title={dialog.title}
          message={dialog.message}
          confirmLabel={tr("menus.deleteBtn")}
          onConfirm={dialog.run}
          onClose={() => setDialog(null)}
        />
      )}
      {menu && <ContextMenu {...menu} onClose={closeMenu} />}
    </section>
  );
}

/** String and JSON values: read-only text until Edit. */
function ValueEditor({
  info,
  item,
  truncated,
  onSave,
}: {
  info: KeyInfo;
  item: KeyItem;
  truncated: boolean;
  /** False when the save was declined: the draft stays. */
  onSave: (value: string) => Promise<boolean>;
}) {
  const tr = useT();
  const json = info.type === "ReJSON-RL";
  const pretty = useMemo(() => prettyJson(item.value), [item.value]);
  const bytes = useMemo(
    () => info.size ?? new TextEncoder().encode(item.value).length,
    [info.size, item.value],
  );
  const [draft, setDraft] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<AppError | null>(null);
  const locked = item.binary
    ? tr("rkey.lossy")
    : truncated
      ? tr("rkey.truncatedLocked")
      : null;

  const save = async () => {
    if (draft === null) return;
    setBusy(true);
    setError(null);
    try {
      if (await onSave(draft)) setDraft(null);
    } catch (e) {
      setError(toAppError(e));
    }
    setBusy(false);
  };

  return (
    <div className="key-body text">
      <div className="key-bar">
        {draft === null ? (
          <button
            type="button"
            className="btn primary"
            disabled={!!locked}
            onClick={() =>
              // Strings are edited raw so saving keeps their exact text.
              setDraft(json ? (pretty ?? item.value) : item.value)
            }
          >
            <Icon name="edit" />
            {tr("rkey.edit")}
          </button>
        ) : (
          <>
            <button
              type="button"
              className="btn primary"
              disabled={busy}
              onClick={save}
            >
              <Icon name="check" />
              {busy ? tr("rkey.saving") : tr("rkey.save")}
            </button>
            <button
              type="button"
              className="btn"
              onClick={() => {
                setDraft(null);
                setError(null);
              }}
            >
              {tr("common.cancel")}
            </button>
          </>
        )}
        <span className="chip">
          {formatSize(bytes)}
          {pretty !== null && !json && " · JSON"}
        </span>
        {locked && <span className="warn">{locked}</span>}
      </div>
      {error && <ErrorBox error={error} />}
      <textarea
        className="value-text"
        aria-label={tr("results.value")}
        spellCheck={false}
        readOnly={draft === null}
        value={draft ?? pretty ?? item.value}
        onChange={(e) => setDraft(e.target.value)}
      />
    </div>
  );
}
