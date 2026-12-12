import { useEffect, useId, useState } from "react";
import { api } from "../../../lib/api";
import type { Host } from "../../../lib/host";
import { type TextKey, useT } from "../../../lib/i18n";
import { confirmAction } from "../../../lib/protect";
import type {
  AppError,
  Connection,
  MysqlGrantScope,
  MysqlNewUser,
} from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { ErrorBox, Modal } from "../../Modal";

type ScopeKind = MysqlGrantScope["kind"];

// Keep in step with the allow-list of db/mysql_tools/users.rs, which is what actually decides.
const TABLE_PRIVILEGES = [
  "SELECT",
  "INSERT",
  "UPDATE",
  "DELETE",
  "CREATE",
  "DROP",
  "ALTER",
  "INDEX",
  "REFERENCES",
  "TRIGGER",
  "CREATE VIEW",
  "SHOW VIEW",
];
const DATABASE_PRIVILEGES = [
  "CREATE TEMPORARY TABLES",
  "LOCK TABLES",
  "EXECUTE",
  "CREATE ROUTINE",
  "ALTER ROUTINE",
  "EVENT",
];
const GLOBAL_PRIVILEGES = [
  "FILE",
  "PROCESS",
  "RELOAD",
  "REPLICATION CLIENT",
  "REPLICATION SLAVE",
  "SHOW DATABASES",
  "SHUTDOWN",
  "SUPER",
  "CREATE USER",
  "CREATE TABLESPACE",
];
const ALL = "ALL PRIVILEGES";

const PRESETS: { label: TextKey; privileges: string[] }[] = [
  { label: "panels.myUser.presetRead", privileges: ["SELECT", "SHOW VIEW"] },
  {
    label: "panels.myUser.presetReadWrite",
    privileges: [
      "SELECT",
      "INSERT",
      "UPDATE",
      "DELETE",
      "EXECUTE",
      "SHOW VIEW",
      "CREATE TEMPORARY TABLES",
      "LOCK TABLES",
    ],
  },
  { label: "panels.myUser.presetAll", privileges: [ALL] },
];

/** The individual privileges valid at a scope: a table takes only table-level ones. */
function privilegesFor(scope: ScopeKind): string[] {
  if (scope === "table") return TABLE_PRIVILEGES;
  if (scope === "database")
    return [...TABLE_PRIVILEGES, ...DATABASE_PRIVILEGES];
  return [...TABLE_PRIVILEGES, ...DATABASE_PRIVILEGES, ...GLOBAL_PRIVILEGES];
}

/** New user: the form, a review of the exact statements, then create. */
export function NewUserDialog({
  conn,
  host,
  onCreated,
  onClose,
}: {
  conn: Connection;
  host: Host;
  /** The account exists now. */
  onCreated: (user: string, host: string) => void;
  onClose: () => void;
}) {
  const t = useT();
  const [user, setUser] = useState("");
  const [userHost, setUserHost] = useState("%");
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [locked, setLocked] = useState(false);
  const [scope, setScope] = useState<ScopeKind>("database");
  const [database, setDatabase] = useState("");
  const [table, setTable] = useState("");
  const [privileges, setPrivileges] = useState<string[]>(["SELECT"]);
  const [grantOption, setGrantOption] = useState(false);
  const [databases, setDatabases] = useState<string[]>([]);
  const [tables, setTables] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<AppError | null>(null);
  const id = useId();

  useEffect(() => {
    let current = true;
    api.listObjects(conn.id, [], null).then(
      (nodes) => {
        if (!current) return;
        const names = nodes.map((n) => n.name);
        setDatabases(names);
        setDatabase((d) => d || names[0] || "");
      },
      (e) => current && setError(toAppError(e)),
    );
    return () => {
      current = false;
    };
  }, [conn.id]);

  useEffect(() => {
    if (scope !== "table" || !database) return;
    let current = true;
    setTables([]);
    setTable("");
    api.listObjects(conn.id, [database], null).then(
      (nodes) => {
        if (!current) return;
        const names = nodes.map((n) => n.name);
        setTables(names);
        setTable(names[0] ?? "");
      },
      (e) => current && setError(toAppError(e)),
    );
    return () => {
      current = false;
    };
  }, [conn.id, scope, database]);

  const all = privileges.includes(ALL);
  const valid = privilegesFor(scope);
  const changeScope = (next: ScopeKind) => {
    setScope(next);
    setPrivileges((p) =>
      p.filter((x) => x === ALL || privilegesFor(next).includes(x)),
    );
  };

  const submit = async () => {
    const fail = (message: string) => setError({ kind: "invalid", message });
    if (password !== confirm) return fail(t("panels.myUser.mismatch"));
    if (scope !== "global" && !database)
      return fail(t("panels.myUser.pickDatabase"));
    if (scope === "table" && !table) return fail(t("panels.myUser.pickTable"));
    const spec: MysqlNewUser = {
      user,
      host: userHost,
      password,
      scope:
        scope === "global"
          ? { kind: "global" }
          : scope === "database"
            ? { kind: "database", database }
            : { kind: "table", database, table },
      privileges,
      grantOption,
      locked,
    };
    setBusy(true);
    setError(null);
    try {
      const statements = await api.mysqlCreateUserPreview(spec);
      const ok = await confirmAction(host, conn, {
        title: t("panels.myUser.confirmTitle"),
        message: (
          <>
            {t("panels.myUser.confirmText")}
            <span className="my-pre" style={{ display: "block", marginTop: 8 }}>
              {statements}
            </span>
          </>
        ),
        confirmLabel: t("panels.myUser.confirmTitle"),
        danger: false,
      });
      if (!ok) return;
      await api.mysqlCreateUser(conn.id, spec);
      host.notify(t("panels.myUser.created", { user, host: userHost }));
      onCreated(user, userHost);
    } catch (e) {
      setError(toAppError(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      title={t("panels.myUser.title")}
      className="wide"
      onClose={onClose}
      onSubmit={() => void submit()}
      actions={
        <>
          <button type="button" className="btn ghost" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button type="submit" className="btn primary" disabled={busy}>
            {t("panels.myUser.create")}
          </button>
        </>
      }
    >
      <div className="field">
        <label htmlFor={`${id}-user`}>{t("panels.myUser.user")}</label>
        <input
          type="text"
          id={`${id}-user`}
          value={user}
          required
          // biome-ignore lint/a11y/noAutofocus: the first field of a dialog that just opened.
          autoFocus
          spellCheck={false}
          autoComplete="off"
          onChange={(e) => setUser(e.target.value)}
        />
      </div>
      <div className="field">
        <label htmlFor={`${id}-host`}>{t("panels.myUser.host")}</label>
        <input
          type="text"
          id={`${id}-host`}
          value={userHost}
          required
          spellCheck={false}
          autoComplete="off"
          onChange={(e) => setUserHost(e.target.value)}
        />
      </div>
      <p className="hint">{t("panels.myUser.hostHint")}</p>
      <div className="field">
        <label htmlFor={`${id}-pw`}>{t("panels.myUser.password")}</label>
        <input
          id={`${id}-pw`}
          type="password"
          value={password}
          autoComplete="new-password"
          onChange={(e) => setPassword(e.target.value)}
        />
      </div>
      <div className="field">
        <label htmlFor={`${id}-pw2`}>{t("panels.myUser.confirm")}</label>
        <input
          id={`${id}-pw2`}
          type="password"
          value={confirm}
          autoComplete="new-password"
          onChange={(e) => setConfirm(e.target.value)}
        />
      </div>
      <p className="hint">{t("panels.myUser.pluginHint")}</p>
      <label className="check">
        <input
          type="checkbox"
          checked={locked}
          onChange={(e) => setLocked(e.target.checked)}
        />
        {t("panels.myUser.lock")}
      </label>
      <div className="field">
        <label htmlFor={`${id}-scope`}>{t("panels.myUser.privilegesOn")}</label>
        <select
          id={`${id}-scope`}
          value={scope}
          onChange={(e) => changeScope(e.target.value as ScopeKind)}
        >
          <option value="global">{t("panels.myUser.scopeGlobal")}</option>
          <option value="database">{t("panels.myUser.scopeDatabase")}</option>
          <option value="table">{t("panels.myUser.scopeTable")}</option>
        </select>
      </div>
      {scope !== "global" && (
        <div className="field">
          <label htmlFor={`${id}-db`}>{t("panels.myUser.database")}</label>
          <select
            id={`${id}-db`}
            value={database}
            onChange={(e) => setDatabase(e.target.value)}
          >
            {databases.map((d) => (
              <option key={d} value={d}>
                {d}
              </option>
            ))}
          </select>
        </div>
      )}
      {scope === "table" && (
        <div className="field">
          <label htmlFor={`${id}-table`}>{t("panels.myUser.table")}</label>
          <select
            id={`${id}-table`}
            value={table}
            onChange={(e) => setTable(e.target.value)}
          >
            {tables.map((name) => (
              <option key={name} value={name}>
                {name}
              </option>
            ))}
          </select>
        </div>
      )}
      <div className="checks">
        {PRESETS.map((p) => (
          <button
            key={p.label}
            type="button"
            className="btn compact ghost"
            onClick={() =>
              setPrivileges(
                p.privileges.filter((x) => x === ALL || valid.includes(x)),
              )
            }
          >
            {t(p.label)}
          </button>
        ))}
        <button
          type="button"
          className="btn compact ghost"
          onClick={() => setPrivileges([])}
        >
          {t("panels.myUser.none")}
        </button>
      </div>
      <div className="checks">
        {valid.map((p) => (
          <label key={p} className="check">
            <input
              type="checkbox"
              checked={all || privileges.includes(p)}
              disabled={all}
              onChange={(e) =>
                setPrivileges((cur) =>
                  e.target.checked ? [...cur, p] : cur.filter((x) => x !== p),
                )
              }
            />
            {p}
          </label>
        ))}
      </div>
      <label className="check">
        <input
          type="checkbox"
          checked={grantOption}
          onChange={(e) => setGrantOption(e.target.checked)}
        />
        WITH GRANT OPTION
      </label>
      {error && <ErrorBox error={error} />}
    </Modal>
  );
}
