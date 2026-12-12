import { useEffect, useId, useRef, useState } from "react";
import { api } from "../../../lib/api";
import type { Host } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { confirmAction } from "../../../lib/protect";
import type {
  AppError,
  Connection,
  MongoNewUser,
  MongoRoleRef,
} from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { ErrorBox, Modal } from "../../Modal";

/** Roles a user can hold on any database. */
const COMMON_ROLES = ["read", "readWrite", "dbAdmin", "userAdmin", "dbOwner"];
/** Roles that only exist on the admin database (the server refuses them anywhere else). */
const ADMIN_ROLES = [
  "readAnyDatabase",
  "readWriteAnyDatabase",
  "clusterMonitor",
  "root",
];

/** One role row; `key` keeps its inputs steady while rows are added and removed. */
interface Row extends MongoRoleRef {
  key: number;
}

/** New user: the form, a review of the exact command, then createUser. */
export function NewUserDialog({
  conn,
  host,
  db,
  databases,
  onCreated,
  onClose,
}: {
  conn: Connection;
  host: Host;
  /** The panel's database: where the user goes by default. */
  db: string;
  /** Names offered for the database fields. */
  databases: string[];
  /** The user exists now, in `db`. */
  onCreated: (db: string, user: string) => void;
  onClose: () => void;
}) {
  const t = useT();
  const [user, setUser] = useState("");
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [authDb, setAuthDb] = useState(db);
  const keys = useRef(1);
  const [rows, setRows] = useState<Row[]>([{ key: 0, role: "readWrite", db }]);
  const [custom, setCustom] = useState<Record<string, string[]>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<AppError | null>(null);
  const id = useId();
  const listId = `${id}-dbs`;

  // Custom roles of every database a row names. Listing them is a convenience: the common
  // roles work without it, so a database that cannot be asked just has none.
  const wanted = [...new Set(rows.map((r) => r.db.trim()).filter(Boolean))];
  const missing = wanted.filter((d) => custom[d] === undefined).join("\n");
  useEffect(() => {
    let current = true;
    for (const name of missing.split("\n").filter(Boolean)) {
      api
        .mongoRoles(conn.id, name)
        .catch(() => [] as string[])
        .then(
          (roles) => current && setCustom((c) => ({ ...c, [name]: roles })),
        );
    }
    return () => {
      current = false;
    };
  }, [conn.id, missing]);

  const allowed = (database: string) => [
    ...COMMON_ROLES,
    ...(database.trim() === "admin" ? ADMIN_ROLES : []),
    ...(custom[database.trim()] ?? []),
  ];
  const setRow = (key: number, patch: Partial<MongoRoleRef>) =>
    setRows((all) =>
      all.map((r) => {
        if (r.key !== key) return r;
        const next = { ...r, ...patch };
        // A role the new database does not have falls back to the usual one.
        return allowed(next.db).includes(next.role)
          ? next
          : { ...next, role: "readWrite" };
      }),
    );
  const addRow = () =>
    setRows((all) => [
      ...all,
      { key: keys.current++, role: "readWrite", db: all[0]?.db ?? authDb },
    ]);
  /** Replaces the roles with one role on the first row's database. */
  const preset = (role: string) =>
    setRows([{ key: keys.current++, role, db: rows[0]?.db || authDb }]);

  const submit = async () => {
    if (password !== confirm) {
      setError({ kind: "invalid", message: t("mongo.newUser.mismatch") });
      return;
    }
    const spec: MongoNewUser = {
      db: authDb.trim(),
      user: user.trim(),
      password,
      roles: rows.map(({ role, db: roleDb }) => ({
        role,
        db: roleDb.trim(),
      })),
    };
    setBusy(true);
    setError(null);
    try {
      const command = await api.mongoCreateUserPreview(spec);
      const ok = await confirmAction(host, conn, {
        title: t("mongo.newUser.confirmTitle"),
        message: (
          <>
            {t("mongo.newUser.confirmText", { db: spec.db })}
            <span className="mp-pre">{command}</span>
          </>
        ),
        confirmLabel: t("mongo.newUser.confirmLabel"),
        danger: false,
      });
      if (!ok) return;
      await api.mongoCreateUser(conn.id, spec);
      host.notify(t("mongo.newUser.created", { user: spec.user, db: spec.db }));
      onCreated(spec.db, spec.user);
    } catch (e) {
      setError(toAppError(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      title={t("mongo.newUser.title")}
      className="wide"
      onClose={onClose}
      onSubmit={() => void submit()}
      actions={
        <>
          <button type="button" className="btn ghost" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button type="submit" className="btn primary" disabled={busy}>
            {t("mongo.newUser.create")}
          </button>
        </>
      }
    >
      <datalist id={listId}>
        {databases.map((d) => (
          <option key={d} value={d} />
        ))}
      </datalist>
      <div className="field">
        <label htmlFor={`${id}-user`}>{t("mongo.newUser.user")}</label>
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
        <label htmlFor={`${id}-pw`}>{t("mongo.newUser.password")}</label>
        <input
          id={`${id}-pw`}
          type="password"
          value={password}
          required
          autoComplete="new-password"
          onChange={(e) => setPassword(e.target.value)}
        />
      </div>
      <div className="field">
        <label htmlFor={`${id}-pw2`}>{t("mongo.newUser.confirm")}</label>
        <input
          id={`${id}-pw2`}
          type="password"
          value={confirm}
          required
          autoComplete="new-password"
          onChange={(e) => setConfirm(e.target.value)}
        />
      </div>
      <div className="field">
        <label htmlFor={`${id}-auth`}>{t("mongo.newUser.authDb")}</label>
        <input
          type="text"
          id={`${id}-auth`}
          list={listId}
          value={authDb}
          required
          spellCheck={false}
          autoComplete="off"
          onChange={(e) => setAuthDb(e.target.value)}
        />
      </div>
      <p className="hint">
        {t("mongo.newUser.authHint", { db: authDb.trim() || "…" })}
      </p>
      <div className="mp-roles">
        <div className="mp-roles-head">
          <strong>{t("mongo.newUser.roles")}</strong>
          <span className="spacer" />
          {(
            [
              ["read", "mongo.newUser.presetRead"],
              ["readWrite", "mongo.newUser.presetReadWrite"],
              ["dbOwner", "mongo.newUser.presetOwner"],
            ] as const
          ).map(([role, label]) => (
            <button
              key={role}
              type="button"
              className="btn compact ghost"
              onClick={() => preset(role)}
            >
              {t(label)}
            </button>
          ))}
        </div>
        {rows.length === 0 && (
          <p className="hint">{t("mongo.newUser.noRoles")}</p>
        )}
        {rows.map((row) => (
          <div className="mp-role-row" key={row.key}>
            <select
              aria-label={t("mongo.newUser.role")}
              value={row.role}
              onChange={(e) => setRow(row.key, { role: e.target.value })}
            >
              <optgroup label={t("mongo.newUser.rolesCommon")}>
                {COMMON_ROLES.map((r) => (
                  <option key={r} value={r}>
                    {r}
                  </option>
                ))}
              </optgroup>
              {row.db.trim() === "admin" && (
                <optgroup label={t("mongo.newUser.rolesAdmin")}>
                  {ADMIN_ROLES.map((r) => (
                    <option key={r} value={r}>
                      {r}
                    </option>
                  ))}
                </optgroup>
              )}
              {(custom[row.db.trim()] ?? []).length > 0 && (
                <optgroup label={t("mongo.newUser.rolesCustom")}>
                  {(custom[row.db.trim()] ?? []).map((r) => (
                    <option key={r} value={r}>
                      {r}
                    </option>
                  ))}
                </optgroup>
              )}
            </select>
            <input
              type="text"
              aria-label={t("mongo.newUser.roleDb")}
              list={listId}
              value={row.db}
              required
              spellCheck={false}
              autoComplete="off"
              onChange={(e) => setRow(row.key, { db: e.target.value })}
            />
            <button
              type="button"
              className="btn compact ghost"
              onClick={() => setRows((all) => all.filter((r) => r !== row))}
            >
              {t("mongo.newUser.removeRole")}
            </button>
          </div>
        ))}
        <button type="button" className="btn compact ghost" onClick={addRow}>
          {t("mongo.newUser.addRole")}
        </button>
      </div>
      {error && <ErrorBox error={error} />}
    </Modal>
  );
}
