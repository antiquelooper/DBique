import { useId, useState } from "react";
import { api } from "../../../lib/api";
import type { Host } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { confirmAction } from "../../../lib/protect";
import type { AppError, Connection, PgNewRole } from "../../../lib/types";
import { toAppError } from "../../../lib/util";
import { ErrorBox, Modal } from "../../Modal";

/** New role: the form, a review of the exact statement (password masked), then create. */
export function NewRoleDialog({
  conn,
  host,
  roles,
  onCreated,
  onClose,
}: {
  conn: Connection;
  host: Host;
  /** The server's roles, to pick the new role's memberships from. */
  roles: string[];
  /** The role exists now. */
  onCreated: (name: string) => void;
  onClose: () => void;
}) {
  const t = useT();
  const [name, setName] = useState("");
  const [login, setLogin] = useState(true);
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [superuser, setSuperuser] = useState(false);
  const [createDb, setCreateDb] = useState(false);
  const [createRole, setCreateRole] = useState(false);
  const [replication, setReplication] = useState(false);
  const [limit, setLimit] = useState("");
  const [validUntil, setValidUntil] = useState("");
  const [memberOf, setMemberOf] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<AppError | null>(null);
  const id = useId();

  const submit = async () => {
    if (password !== confirm)
      return setError({ kind: "invalid", message: t("pgroles.mismatch") });
    const spec: PgNewRole = {
      name,
      login,
      password,
      superuser,
      createDb,
      createRole,
      replication,
      connectionLimit: limit.trim() === "" ? null : Number(limit),
      validUntil,
      memberOf,
    };
    setBusy(true);
    setError(null);
    try {
      const statement = await api.postgresCreateRolePreview(spec);
      const ok = await confirmAction(host, conn, {
        title: t("pgroles.confirmTitle"),
        message: (
          <>
            {t("pgroles.confirmText")}
            <span className="my-pre" style={{ display: "block", marginTop: 8 }}>
              {statement}
            </span>
          </>
        ),
        confirmLabel: t("pgroles.confirmTitle"),
        danger: false,
      });
      if (!ok) return;
      await api.postgresCreateRole(conn.id, spec);
      host.notify(t("pgroles.created", { name }));
      onCreated(name);
    } catch (e) {
      setError(toAppError(e));
    } finally {
      setBusy(false);
    }
  };

  const flag = (
    label: string,
    checked: boolean,
    set: (on: boolean) => void,
  ) => (
    <label key={label} className="check">
      <input
        type="checkbox"
        checked={checked}
        onChange={(e) => set(e.target.checked)}
      />
      {label}
    </label>
  );

  return (
    <Modal
      title={t("pgroles.newTitle")}
      className="wide"
      onClose={onClose}
      onSubmit={() => void submit()}
      actions={
        <>
          <button type="button" className="btn ghost" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button type="submit" className="btn primary" disabled={busy}>
            {t("pgroles.create")}
          </button>
        </>
      }
    >
      <div className="field">
        <label htmlFor={`${id}-name`}>{t("pgroles.name")}</label>
        <input
          type="text"
          id={`${id}-name`}
          value={name}
          required
          // biome-ignore lint/a11y/noAutofocus: the first field of a dialog that just opened.
          autoFocus
          spellCheck={false}
          autoComplete="off"
          onChange={(e) => setName(e.target.value)}
        />
      </div>
      {flag(t("pgroles.canLogin"), login, setLogin)}
      <div className="field">
        <label htmlFor={`${id}-pw`}>{t("pgroles.password")}</label>
        <input
          id={`${id}-pw`}
          type="password"
          value={password}
          autoComplete="new-password"
          onChange={(e) => setPassword(e.target.value)}
        />
      </div>
      <div className="field">
        <label htmlFor={`${id}-pw2`}>{t("pgroles.confirm")}</label>
        <input
          id={`${id}-pw2`}
          type="password"
          value={confirm}
          autoComplete="new-password"
          onChange={(e) => setConfirm(e.target.value)}
        />
      </div>
      <p className="hint">{t("pgroles.passwordHint")}</p>
      <div className="checks">
        {flag(t("pgroles.superuser"), superuser, setSuperuser)}
        {flag(t("pgroles.createDb"), createDb, setCreateDb)}
        {flag(t("pgroles.createRole"), createRole, setCreateRole)}
        {flag(t("pgroles.replication"), replication, setReplication)}
      </div>
      <div className="field">
        <label htmlFor={`${id}-limit`}>{t("pgroles.connectionLimit")}</label>
        <input
          id={`${id}-limit`}
          type="number"
          min={0}
          step={1}
          value={limit}
          onChange={(e) => setLimit(e.target.value)}
        />
      </div>
      <p className="hint">{t("pgroles.limitHint")}</p>
      <div className="field">
        <label htmlFor={`${id}-until`}>{t("pgroles.validUntil")}</label>
        <input
          id={`${id}-until`}
          type="date"
          value={validUntil}
          onChange={(e) => setValidUntil(e.target.value)}
        />
      </div>
      {roles.length > 0 && (
        <div className="field top">
          <span>{t("pgroles.memberOf")}</span>
          <div
            className="checks"
            style={{ maxHeight: "9em", overflow: "auto" }}
          >
            {roles.map((r) =>
              flag(r, memberOf.includes(r), (on) =>
                setMemberOf((cur) =>
                  on ? [...cur, r] : cur.filter((x) => x !== r),
                ),
              ),
            )}
          </div>
        </div>
      )}
      {error && <ErrorBox error={error} />}
    </Modal>
  );
}
