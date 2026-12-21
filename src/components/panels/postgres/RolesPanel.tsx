import { useCallback, useState } from "react";
import { api } from "../../../lib/api";
import type { PanelProps } from "../../../lib/host";
import { type TextKey, useT } from "../../../lib/i18n";
import { confirmAction } from "../../../lib/protect";
import type { PgRole, PgRolePrivileges } from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { lazyComponent } from "../../lazyComponent";
import { ErrorBox } from "../../Modal";
import { panelStyle, SearchBox, useLoad } from "../mysql/common";

// Loads on first open, keeping it out of the startup bundle.
const NewRoleDialog = lazyComponent(() =>
  import("./NewRoleDialog").then((m) => m.NewRoleDialog),
);

const KINDS: Record<PgRolePrivileges["tables"][number]["kind"], TextKey> = {
  table: "pgroles.kindTable",
  view: "pgroles.kindView",
  matview: "pgroles.kindMatview",
  foreign: "pgroles.kindForeign",
};

/** Roles: every role of the server, and what the picked one may do. */
export function RolesPanel({ conn, db, host, font }: PanelProps) {
  const t = useT();
  const load = useCallback(() => api.postgresRoles(conn.id), [conn.id]);
  const roles = useLoad(load);
  const [filter, setFilter] = useState("");
  const [picked, setPicked] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  // Tagged with the role they belong to: a load keeps the last data until its own arrives.
  const loadPrivileges = useCallback(
    async () =>
      picked
        ? {
            ...(await api.postgresRolePrivileges(conn.id, picked, db ?? null)),
            of: picked,
          }
        : null,
    [conn.id, db, picked],
  );
  const privileges = useLoad(loadPrivileges);
  const granted = privileges.data?.of === picked ? privileges.data : null;

  const shown = roles.data?.items.find((r) => r.name === picked) ?? null;
  const needle = filter.trim().toLowerCase();
  const items = (roles.data?.items ?? []).filter(
    (r) => !needle || r.name.toLowerCase().includes(needle),
  );

  const drop = async (role: PgRole) => {
    const ok = await confirmAction(host, conn, {
      title: t("pgroles.dropTitle"),
      message: t("pgroles.dropText", { name: role.name }),
      confirmLabel: t("pgroles.dropTitle"),
      typed: role.name,
    });
    if (!ok) return;
    try {
      await api.postgresDropRole(conn.id, role.name);
      host.notify(t("pgroles.dropped", { name: role.name }));
      setPicked(null);
      await roles.reload();
    } catch (e) {
      host.notify(
        `${t("pgroles.dropFailed")}: ${toAppError(e).message}`,
        "error",
      );
    }
  };

  return (
    <div className="my-panel" style={panelStyle(font)}>
      <div className="my-bar">
        <span className="my-title">{t("pgroles.title")}</span>
        <span className="spacer" />
        <button
          type="button"
          className="btn compact ghost"
          disabled={conn.readOnly}
          title={conn.readOnly ? t("conn.badge.roTitle") : undefined}
          onClick={() => setCreating(true)}
        >
          {t("pgroles.new")}
        </button>
        <button
          type="button"
          className="btn compact ghost"
          disabled={roles.loading}
          onClick={() => {
            void roles.reload();
            void privileges.reload();
          }}
        >
          {t("common.refresh")}
        </button>
      </div>
      {creating && (
        <NewRoleDialog
          conn={conn}
          host={host}
          roles={(roles.data?.items ?? []).map((r) => r.name)}
          onClose={() => setCreating(false)}
          onCreated={(name) => {
            setCreating(false);
            setPicked(name);
            void roles.reload();
          }}
        />
      )}
      {roles.error && <ErrorBox error={roles.error} />}
      {roles.data && (
        <div className="my-split">
          <div className="my-list-pane">
            <SearchBox
              value={filter}
              onChange={setFilter}
              label={t("pgroles.search")}
            />
            <ul className="my-list">
              {items.map((r) => (
                <li key={r.name}>
                  <button
                    type="button"
                    aria-pressed={picked === r.name}
                    onClick={() => setPicked(r.name)}
                  >
                    <span className="name">{r.name}</span>
                    {r.superuser && (
                      <span className="my-badge warn">
                        {t("pgroles.badgeSuperuser")}
                      </span>
                    )}
                    {r.canLogin && (
                      <span className="my-badge">
                        {t("pgroles.badgeLogin")}
                      </span>
                    )}
                  </button>
                </li>
              ))}
            </ul>
            {items.length === 0 && filter && (
              <p className="my-note">{t("pgroles.noMatch")}</p>
            )}
            {roles.data.truncated && (
              <p className="my-note warn" style={{ padding: "0 12px" }}>
                {t("pgroles.truncated", { n: roles.data.items.length })}
              </p>
            )}
          </div>
          {/* No top padding: a sticky table header sticks below the padding, so the rows of the
              table would show through the gap above it. The bar has its own. */}
          <div className="my-detail" style={{ paddingTop: 0 }}>
            {!picked && <p className="my-note">{t("pgroles.pick")}</p>}
            {picked && (
              <>
                <div className="my-bar" style={{ position: "static" }}>
                  <span className="my-title">{picked}</span>
                  <span className="spacer" />
                  <button
                    type="button"
                    className="btn compact ghost"
                    disabled={conn.readOnly || !shown}
                    title={conn.readOnly ? t("conn.badge.roTitle") : undefined}
                    onClick={() => shown && void drop(shown)}
                  >
                    {t("pgroles.drop")}
                  </button>
                </div>
                {shown && <Attributes role={shown} />}
                {privileges.error && !privileges.loading && (
                  <ErrorBox error={privileges.error} />
                )}
                {granted ? (
                  <Privileges data={granted} />
                ) : (
                  privileges.loading && (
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

function Attributes({ role }: { role: PgRole }) {
  const t = useT();
  const yesNo = (on: boolean) => t(on ? "pgroles.yes" : "pgroles.no");
  return (
    <dl className="my-kv">
      <dt>{t("pgroles.canLogin")}</dt>
      <dd>{yesNo(role.canLogin)}</dd>
      <dt>{t("pgroles.superuser")}</dt>
      <dd>{yesNo(role.superuser)}</dd>
      <dt>{t("pgroles.createDb")}</dt>
      <dd>{yesNo(role.createDb)}</dd>
      <dt>{t("pgroles.createRole")}</dt>
      <dd>{yesNo(role.createRole)}</dd>
      <dt>{t("pgroles.replication")}</dt>
      <dd>{yesNo(role.replication)}</dd>
      <dt>{t("pgroles.connectionLimit")}</dt>
      <dd>
        {role.connectionLimit < 0
          ? t("pgroles.unlimited")
          : role.connectionLimit}
      </dd>
      <dt>{t("pgroles.validUntil")}</dt>
      <dd>{role.validUntil ?? t("pgroles.never")}</dd>
      <dt>{t("pgroles.memberOf")}</dt>
      <dd>
        {role.memberOf.length > 0
          ? role.memberOf.join(", ")
          : t("pgroles.noneMember")}
      </dd>
    </dl>
  );
}

const mark = (on: boolean) => (on ? "✓" : "");

function Privileges({ data }: { data: PgRolePrivileges }) {
  const t = useT();
  return (
    <>
      <p className="my-note">{t("pgroles.privilegesNote")}</p>
      <section className="my-section">
        <h3>{t("pgroles.databases")}</h3>
        <table className="my-table">
          <thead>
            <tr>
              <th>{t("pgroles.colDatabase")}</th>
              <th>CONNECT</th>
              <th>CREATE</th>
              <th>TEMP</th>
            </tr>
          </thead>
          <tbody>
            {data.databases.map((d) => (
              <tr key={d.name}>
                <td>{d.name}</td>
                <td>{mark(d.connect)}</td>
                <td>{mark(d.create)}</td>
                <td>{mark(d.temp)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </section>
      <section className="my-section">
        <h3>{t("pgroles.schemas", { db: data.database })}</h3>
        <table className="my-table">
          <thead>
            <tr>
              <th>{t("pgroles.colSchema")}</th>
              <th>USAGE</th>
              <th>CREATE</th>
            </tr>
          </thead>
          <tbody>
            {data.schemas.map((s) => (
              <tr key={s.name}>
                <td>{s.name}</td>
                <td>{mark(s.usage)}</td>
                <td>{mark(s.create)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </section>
      <section className="my-section">
        <h3>{t("pgroles.tables", { db: data.database })}</h3>
        {data.tables.length === 0 ? (
          <p className="my-note">{t("pgroles.noTables")}</p>
        ) : (
          <table className="my-table">
            <thead>
              <tr>
                <th>{t("pgroles.colName")}</th>
                <th>{t("pgroles.colKind")}</th>
                <th>{t("pgroles.colPrivileges")}</th>
              </tr>
            </thead>
            <tbody>
              {data.tables.map((x) => (
                <tr key={`${x.schema}\0${x.name}`}>
                  <td>
                    {x.schema}.{x.name}
                  </td>
                  <td>{t(KINDS[x.kind])}</td>
                  <td className="mono">{x.privileges.join(", ")}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </section>
      {data.truncated && (
        <p className="my-note warn">{t("pgroles.listCut", { n: 1000 })}</p>
      )}
    </>
  );
}
