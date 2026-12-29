import { useCallback, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import type { UserAccount } from "../../../lib/types";
import { lazyComponent } from "../../lazyComponent";
import { ErrorBox } from "../../Modal";
import { panelStyle, SearchBox, useLoad } from "./common";

// Loads on first open, keeping it out of the startup bundle.
const NewUserDialog = lazyComponent(() =>
  import("./NewUserDialog").then((m) => m.NewUserDialog),
);

/** `user@host`; a MariaDB role has a name only. */
const nameOf = (u: UserAccount, anonymous: string) =>
  u.role ? u.user : `${u.user || anonymous}@${u.host}`;

/** Users & grants: accounts from mysql.user and the grants of the picked one. */
export function UsersPanel({ conn, host, font }: PanelProps) {
  const t = useT();
  const load = useCallback(() => api.mysqlUsers(conn.id), [conn.id]);
  const users = useLoad(load);
  const [filter, setFilter] = useState("");
  const [picked, setPicked] = useState<UserAccount | null>(null);
  const [creating, setCreating] = useState(false);
  // Tagged with the account they belong to: a load keeps the last data until its own arrives.
  const loadGrants = useCallback(
    async () =>
      picked
        ? {
            ...(await api.mysqlGrants(conn.id, picked.user, picked.host)),
            of: picked,
          }
        : null,
    [conn.id, picked],
  );
  const grants = useLoad(loadGrants);
  const granted = grants.data?.of === picked ? grants.data : null;

  // The listed row has the plugin and flags a just-created placeholder lacks.
  const shown =
    picked &&
    (users.data?.items.find(
      (u) => u.user === picked.user && u.host === picked.host,
    ) ??
      picked);
  const needle = filter.trim().toLowerCase();
  const items = (users.data?.items ?? []).filter(
    (u) => !needle || `${u.user}@${u.host}`.toLowerCase().includes(needle),
  );

  return (
    <div className="my-panel" style={panelStyle(font)}>
      <div className="my-bar">
        <span className="my-title">{t("panels.users.title")}</span>
        <span className="spacer" />
        <button
          type="button"
          className="btn compact ghost"
          onClick={() => setCreating(true)}
        >
          {t("panels.users.new")}
        </button>
        <button
          type="button"
          className="btn compact ghost"
          disabled={users.loading}
          onClick={() => {
            void users.reload();
            void grants.reload();
          }}
        >
          {t("common.refresh")}
        </button>
      </div>
      {creating && (
        <NewUserDialog
          conn={conn}
          host={host}
          onClose={() => setCreating(false)}
          onCreated={(user, userHost) => {
            setCreating(false);
            // Placeholder until the reload brings the real row (plugin, flags).
            setPicked({
              user,
              host: userHost,
              locked: null,
              expired: null,
              plugin: null,
              role: false,
            });
            void users.reload();
          }}
        />
      )}
      {users.error && <ErrorBox error={users.error} />}
      {users.data && (
        <div className="my-split">
          <div className="my-list-pane">
            <SearchBox
              value={filter}
              onChange={setFilter}
              label={t("panels.users.search")}
            />
            <ul className="my-list">
              {items.map((u) => (
                <li key={`${u.user}\0${u.host}`}>
                  <button
                    type="button"
                    aria-pressed={
                      picked?.user === u.user && picked.host === u.host
                    }
                    onClick={() => setPicked(u)}
                  >
                    <span className="name">
                      {nameOf(u, t("panels.users.anonymous"))}
                    </span>
                    {u.role && (
                      <span className="my-badge">{t("panels.users.role")}</span>
                    )}
                    {u.locked && (
                      <span className="my-badge warn">
                        {t("panels.users.locked")}
                      </span>
                    )}
                    {u.expired && (
                      <span className="my-badge warn">
                        {t("panels.users.expired")}
                      </span>
                    )}
                  </button>
                </li>
              ))}
            </ul>
            {users.data.truncated && (
              <p className="my-note warn" style={{ padding: "0 12px" }}>
                {t("panels.users.truncated", { n: users.data.items.length })}
              </p>
            )}
          </div>
          <div className="my-detail">
            {!shown && <p className="my-note">{t("panels.users.pick")}</p>}
            {shown && (
              <>
                <div className="my-bar" style={{ position: "static" }}>
                  <span className="my-title">
                    {nameOf(shown, t("panels.users.anonymous"))}
                  </span>
                  {shown.plugin && (
                    <span className="my-badge">{shown.plugin}</span>
                  )}
                  <span className="spacer" />
                  <button
                    type="button"
                    className="btn compact ghost"
                    disabled={!granted}
                    onClick={() =>
                      host.newQuery(conn.id, granted?.script ?? "")
                    }
                  >
                    {t("panels.users.generate")}
                  </button>
                  <button
                    type="button"
                    className="btn compact ghost"
                    disabled={!granted}
                    onClick={() =>
                      host.copy(
                        granted?.grants.map((g) => `${g};`).join("\n") ?? "",
                        t("panels.users.grantsWhat"),
                      )
                    }
                  >
                    {t("panels.users.copyGrants")}
                  </button>
                </div>
                {grants.error && !grants.loading && (
                  <ErrorBox error={grants.error} />
                )}
                {granted ? (
                  <pre className="my-pre">
                    {granted.grants.join(";\n")}
                    {granted.grants.length > 0 && ";"}
                  </pre>
                ) : (
                  grants.loading && (
                    <p className="my-note">{t("common.loading")}</p>
                  )
                )}
              </>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
