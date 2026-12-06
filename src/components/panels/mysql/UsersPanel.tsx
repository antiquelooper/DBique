import { useCallback, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import type { UserAccount } from "../../../lib/types";
import { ErrorBox } from "../../Modal";
import { panelStyle, SearchBox, useLoad } from "./common";
import { NewUserDialog } from "./NewUserDialog";

/** Users & grants: accounts from mysql.user and the grants of the picked one. */
export function UsersPanel({ conn, host, font }: PanelProps) {
  const t = useT();
  const load = useCallback(() => api.mysqlUsers(conn.id), [conn.id]);
  const users = useLoad(load);
  const [filter, setFilter] = useState("");
  const [picked, setPicked] = useState<UserAccount | null>(null);
  const [creating, setCreating] = useState(false);
  const loadGrants = useCallback(
    () =>
      picked
        ? api.mysqlGrants(conn.id, picked.user, picked.host)
        : Promise.resolve(null),
    [conn.id, picked],
  );
  const grants = useLoad(loadGrants);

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
          className="btn compact"
          onClick={() => setCreating(true)}
        >
          {t("panels.users.new")}
        </button>
        <button
          type="button"
          className="btn compact"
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
                      {u.user || t("panels.users.anonymous")}@{u.host}
                    </span>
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
                    {shown.user || t("panels.users.anonymous")}@{shown.host}
                  </span>
                  {shown.plugin && (
                    <span className="my-badge">{shown.plugin}</span>
                  )}
                  <span className="spacer" />
                  <button
                    type="button"
                    className="btn compact"
                    disabled={!grants.data}
                    onClick={() =>
                      host.newQuery(conn.id, grants.data?.script ?? "")
                    }
                  >
                    {t("panels.users.generate")}
                  </button>
                  <button
                    type="button"
                    className="btn compact"
                    disabled={!grants.data}
                    onClick={() =>
                      host.copy(
                        grants.data?.grants.map((g) => `${g};`).join("\n") ??
                          "",
                        t("panels.users.grantsWhat"),
                      )
                    }
                  >
                    {t("panels.users.copyGrants")}
                  </button>
                </div>
                {grants.error && <ErrorBox error={grants.error} />}
                {grants.data && (
                  <pre className="my-pre">
                    {grants.data.grants.join(";\n")}
                    {grants.data.grants.length > 0 && ";"}
                  </pre>
                )}
              </>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
