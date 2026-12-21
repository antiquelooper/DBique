import { useCallback, useMemo, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { lazyComponent } from "../../lazyComponent";
import { ErrorBox } from "../../Modal";
import { PanelBar, useLoad } from "./common";

// Loads on first open, keeping it out of the startup bundle.
const NewUserDialog = lazyComponent(() =>
  import("./NewUserDialog").then((m) => m.NewUserDialog),
);

/** usersInfo of one database at a time, and New user…. */
export function UsersPanel({ conn, db, active, host }: PanelProps) {
  const t = useT();
  const [selected, setSelected] = useState(db ?? "admin");
  const [creating, setCreating] = useState(false);
  /** The user just created, highlighted in its database's list. */
  const [picked, setPicked] = useState<string | null>(null);
  const listDatabases = useCallback(
    () => api.listObjects(conn.id, [], null),
    [conn.id],
  );
  const databases = useLoad(listDatabases, active, null);
  // The admin database holds the cluster-wide users; the others hold their own.
  const names = useMemo(
    () => [
      ...new Set([
        "admin",
        selected,
        ...(databases.data ?? []).map((n) => n.name),
      ]),
    ],
    [databases.data, selected],
  );
  // Tagged with their database: a load keeps the last list until its own arrives.
  const load = useCallback(
    async () => ({
      db: selected,
      users: await api.mongoUsers(conn.id, selected),
    }),
    [conn.id, selected],
  );
  const { data: loaded, error, loading, reload } = useLoad(load, active, null);
  const data = loaded?.db === selected ? loaded.users : null;

  return (
    <div className="mp">
      <PanelBar
        title={t("mongo.users.title")}
        loading={loading}
        onRefresh={reload}
      >
        <label>
          {t("mongo.users.database")}
          <select
            value={selected}
            onChange={(e) => setSelected(e.target.value)}
          >
            {names.map((n) => (
              <option key={n} value={n}>
                {n}
              </option>
            ))}
          </select>
        </label>
        <button
          type="button"
          className="btn compact ghost"
          onClick={() => setCreating(true)}
        >
          {t("mongo.users.new")}
        </button>
      </PanelBar>
      {creating && (
        <NewUserDialog
          conn={conn}
          host={host}
          db={selected}
          databases={names}
          onClose={() => setCreating(false)}
          onCreated={(userDb, user) => {
            setCreating(false);
            setPicked(`${userDb}\0${user}`);
            // The list of the new user's database, which may not be the one shown.
            if (userDb === selected) void reload();
            else setSelected(userDb);
          }}
        />
      )}
      <div className="mp-body">
        {error && !loading && <ErrorBox error={error} />}
        {data && data.length === 0 && (
          <p className="mp-note">{t("mongo.users.none", { db: selected })}</p>
        )}
        {data && data.length > 0 && (
          <table className="mp-table">
            <thead>
              <tr>
                <th>{t("mongo.users.user")}</th>
                <th>{t("mongo.users.database")}</th>
                <th>{t("mongo.users.roles")}</th>
                <th>{t("mongo.users.mechanisms")}</th>
              </tr>
            </thead>
            <tbody>
              {data.map((u) => (
                <tr
                  key={`${u.db}.${u.user}`}
                  className={
                    picked === `${u.db}\0${u.user}` ? "selected" : undefined
                  }
                >
                  <td>{u.user}</td>
                  <td>{u.db}</td>
                  <td>
                    {u.roles.map((r) => (
                      <span
                        key={`${r.db}.${r.role}`}
                        className="mp-chip accent"
                      >
                        {r.role}@{r.db}
                      </span>
                    ))}
                  </td>
                  <td>
                    {u.mechanisms.map((m) => (
                      <span key={m} className="mp-chip">
                        {m}
                      </span>
                    ))}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}
