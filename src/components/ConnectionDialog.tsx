import { useEffect, useId, useState } from "react";
import { api } from "../lib/api";
import { recordsHistory } from "../lib/history";
import { type TextKey, useT } from "../lib/i18n";
import type {
  AppError,
  Connection,
  ConnectionSecrets,
  Folder,
  Kind,
  SshTunnel,
} from "../lib/types";
import {
  DEFAULT_PORT,
  folderOptions,
  KIND_LABEL,
  toAppError,
} from "../lib/util";
import { EngineIcon } from "./Icon";
import { ErrorBox, Modal } from "./Modal";

// A stable ref callback runs once, when the element mounts: the dialog body scrolls, so the trust
// question with its buttons is brought into view as it appears (not on every later render).
const revealOnce = (el: HTMLElement | null) =>
  el?.scrollIntoView({ block: "nearest" });

const KINDS = Object.keys(DEFAULT_PORT) as Kind[];

const DATABASE_HINT: Record<Kind, TextKey> = {
  mysql: "conn.hint.mysql",
  mongodb: "conn.hint.mongodb",
  redis: "conn.hint.redis",
};

const NEW_SSH: SshTunnel = {
  host: "",
  port: 22,
  username: "",
  auth: "password",
  keyPath: null,
  verifyHostKey: true,
  hostKey: null,
};

/** The SSH host key the server presented, waiting for the user's answer. */
interface Trust {
  fingerprint: string;
  answer: (trusted: boolean) => void;
}

export function ConnectionDialog({
  conn,
  folderId,
  folders,
  onClose,
  onSaved,
}: {
  /** null = new connection, created in `folderId`. */
  conn: Connection | null;
  folderId: string | null;
  folders: Folder[];
  onClose: () => void;
  onSaved: (conn: Connection) => void;
}) {
  const t = useT();
  const isNew = conn === null;
  const [form, setForm] = useState<Connection>(
    conn ?? {
      id: "",
      name: "",
      folderId,
      kind: "mysql",
      host: "127.0.0.1",
      port: DEFAULT_PORT.mysql,
      username: null,
      database: null,
      tls: false,
      srv: false,
      production: false,
      readOnly: false,
      ssh: null,
      authDatabase: null,
    },
  );
  const [password, setPassword] = useState("");
  const [clearPassword, setClearPassword] = useState(false);
  const [sshSecret, setSshSecret] = useState("");
  const [clearSshSecret, setClearSshSecret] = useState(false);
  // What the keyring holds, so "not set" can be said; null until known (and when it cannot be read).
  const [secrets, setSecrets] = useState<ConnectionSecrets | null>(null);
  const [busy, setBusy] = useState<"test" | "save" | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [trust, setTrust] = useState<Trust | null>(null);
  // The user's choice for query history; null: never chose, so Production is off and the rest on.
  const [history, setHistory] = useState<boolean | null>(null);
  const hostId = useId();
  const engineId = useId();
  const sshAuthId = useId();

  useEffect(() => {
    if (conn) {
      api.connectionSecrets(conn.id).then(setSecrets, () => {});
      api.historyEnabled(conn.id).then(setHistory, () => {});
    }
  }, [conn]);

  const set = <K extends keyof Connection>(key: K, value: Connection[K]) =>
    setForm((f) => ({ ...f, [key]: value }));

  /** Another SSH server is another host key: a changed address forgets the trusted one. */
  const setSsh = (patch: Partial<SshTunnel>) =>
    setForm((f) => ({
      ...f,
      ssh: f.ssh && {
        ...f.ssh,
        ...patch,
        ...("host" in patch || "port" in patch ? { hostKey: null } : {}),
      },
    }));

  const toggleSsh = (on: boolean) =>
    setForm((f) => ({
      ...f,
      ssh: on ? (f.ssh ?? NEW_SSH) : null,
      // TLS and SRV cannot go through the tunnel.
      tls: on ? false : f.tls,
      srv: on ? false : f.srv,
    }));

  const changeKind = (kind: Kind) =>
    setForm((f) => ({
      ...f,
      kind,
      // Follow the engine's default port unless the user typed a custom one.
      port:
        !f.port || f.port === DEFAULT_PORT[f.kind]
          ? DEFAULT_PORT[kind]
          : f.port,
    }));

  const payload = (): Connection => ({
    ...form,
    name: form.name.trim(),
    host: form.host.trim(),
    username: form.username?.trim() || null,
    database: form.database?.trim() || null,
    srv: form.kind === "mongodb" && form.srv,
    authDatabase:
      form.kind === "mongodb" ? form.authDatabase?.trim() || null : null,
    ssh: form.ssh && {
      ...form.ssh,
      host: form.ssh.host.trim(),
      username: form.ssh.username.trim(),
    },
  });
  // Empty on edit keeps the stored password; on a new connection it just means "no password".
  const passwordArg = clearPassword ? "" : password || (isNew ? "" : null);
  const sshSecretArg = clearSshSecret ? "" : sshSecret || (isNew ? "" : null);

  /**
   * The connection to test or save. With a tunnel whose host key is not trusted yet, the key
   * is fetched and shown first; no answer, or "no", gives null.
   */
  const trusted = async (): Promise<Connection | null> => {
    const c = payload();
    const ssh = c.ssh;
    if (!ssh?.verifyHostKey || ssh.hostKey) return c;
    let fingerprint: string;
    try {
      fingerprint = await api.sshHostKey(ssh);
    } catch (e) {
      const err = toAppError(e);
      setError({
        ...err,
        message: `${t("conn.ssh.trustFailed")}: ${err.message}`,
      });
      return null;
    }
    const yes = await new Promise<boolean>((answer) =>
      setTrust({ fingerprint, answer }),
    );
    setTrust(null);
    if (!yes) return null;
    setSsh({ hostKey: fingerprint });
    return { ...c, ssh: { ...ssh, hostKey: fingerprint } };
  };

  const test = async (formEl: HTMLFormElement | null) => {
    if (!formEl?.reportValidity()) return;
    setBusy("test");
    setError(null);
    setNotice(null);
    try {
      const c = await trusted();
      if (c) {
        await api.testConnection(c, passwordArg, c.ssh ? sshSecretArg : null);
        setNotice(t("conn.testOk"));
      }
    } catch (e) {
      setError(toAppError(e));
    } finally {
      setBusy(null);
    }
  };

  const save = async () => {
    setBusy("save");
    setError(null);
    setNotice(null);
    try {
      const c = await trusted();
      if (c) {
        const saved = await api.saveConnection(c, passwordArg, sshSecretArg);
        // Kept beside the history files, not in the connection. The connection is saved already:
        // if this fails, history keeps its default rather than offering to save a second copy.
        if (history !== null) {
          await api.historySetEnabled(saved.id, history).catch(() => {});
        }
        onSaved(saved);
      } else setBusy(null);
    } catch (e) {
      setError(toAppError(e));
      setBusy(null);
    }
  };

  const chooseKey = async () => {
    try {
      const path = await api.pickSshKey();
      if (path) setSsh({ keyPath: path });
    } catch (e) {
      setError(toAppError(e));
    }
  };

  const ssh = form.ssh;
  const storedSsh = secrets?.ssh ?? !isNew;
  const sshSecretHint = (optionalHint: string) =>
    isNew
      ? optionalHint
      : secrets === null || secrets.ssh
        ? t("conn.ssh.secretKeep")
        : t("conn.ssh.secretUnset");

  return (
    <Modal
      title={
        isNew
          ? t("conn.dialog.new")
          : t("conn.dialog.edit", { name: conn.name })
      }
      onClose={onClose}
      onSubmit={save}
      actions={
        <>
          <button
            type="button"
            className="btn"
            disabled={busy !== null || trust !== null}
            onClick={(e) => test(e.currentTarget.form)}
          >
            {busy === "test" ? t("conn.testing") : t("conn.test")}
          </button>
          <span className="spacer" />
          <button type="button" className="btn" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button
            type="submit"
            className="btn primary"
            disabled={busy !== null || trust !== null}
          >
            {busy === "save" ? t("conn.saving") : t("conn.save")}
          </button>
        </>
      }
    >
      <label className="field">
        <span>{t("conn.field.name")}</span>
        <input
          type="text"
          required
          value={form.name}
          placeholder="orders-primary"
          onChange={(e) => set("name", e.target.value)}
        />
      </label>
      <label className="field">
        <span>{t("conn.field.folder")}</span>
        <select
          value={form.folderId ?? ""}
          onChange={(e) => set("folderId", e.target.value || null)}
        >
          <option value="">{t("conn.field.root")}</option>
          {folderOptions(folders).map((o) => (
            <option key={o.id} value={o.id}>
              {o.label}
            </option>
          ))}
        </select>
      </label>
      <div className="field">
        <span id={engineId}>{t("conn.field.engine")}</span>
        <div className="engines" role="radiogroup" aria-labelledby={engineId}>
          {KINDS.map((k) => (
            <label key={k} className="engine">
              <input
                type="radio"
                name={engineId}
                className="sr-only"
                checked={form.kind === k}
                onChange={() => changeKind(k)}
              />
              <EngineIcon kind={k} />
              {KIND_LABEL[k]}
            </label>
          ))}
        </div>
      </div>
      <div className="field">
        <span>{t("conn.route")}</span>
        <fieldset className="segmented" aria-label={t("conn.route")}>
          <button
            type="button"
            aria-pressed={ssh === null}
            onClick={() => toggleSsh(false)}
          >
            {t("conn.route.direct")}
          </button>
          <button
            type="button"
            aria-pressed={ssh !== null}
            onClick={() => toggleSsh(true)}
          >
            {t("conn.ssh.section")}
          </button>
        </fieldset>
      </div>
      {ssh && (
        <div className="ssh-group">
          <div className="field">
            <span>{t("conn.ssh.host")}</span>
            <div className="field-row">
              <input
                type="text"
                required
                value={ssh.host}
                placeholder="bastion.example.com"
                aria-label={t("conn.ssh.host")}
                onChange={(e) => setSsh({ host: e.target.value })}
              />
              <input
                type="number"
                className="port"
                aria-label={t("conn.field.port")}
                title={t("conn.field.port")}
                required
                min={1}
                max={65535}
                value={ssh.port || ""}
                onChange={(e) => setSsh({ port: e.target.valueAsNumber || 0 })}
              />
            </div>
          </div>
          <label className="field">
            <span>{t("conn.ssh.user")}</span>
            <input
              type="text"
              required
              autoComplete="off"
              value={ssh.username}
              onChange={(e) => setSsh({ username: e.target.value })}
            />
          </label>
          <div className="field">
            <span id={sshAuthId}>{t("conn.ssh.auth")}</span>
            <div
              className="checks"
              role="radiogroup"
              aria-labelledby={sshAuthId}
            >
              {(["password", "key"] as const).map((auth) => (
                <label key={auth} className="check">
                  <input
                    type="radio"
                    name={sshAuthId}
                    checked={ssh.auth === auth}
                    onChange={() => setSsh({ auth })}
                  />
                  {t(
                    auth === "password"
                      ? "conn.ssh.authPassword"
                      : "conn.ssh.authKey",
                  )}
                </label>
              ))}
            </div>
          </div>
          {ssh.auth === "key" && (
            <div className="field">
              <span>{t("conn.ssh.keyFile")}</span>
              <div className="field-row">
                <input
                  type="text"
                  readOnly
                  required
                  value={ssh.keyPath ?? ""}
                  placeholder={t("conn.ssh.keyNone")}
                  aria-label={t("conn.ssh.keyFile")}
                  title={ssh.keyPath ?? undefined}
                />
                <button type="button" className="btn" onClick={chooseKey}>
                  {t("conn.ssh.choose")}
                </button>
              </div>
            </div>
          )}
          <label className="field">
            <span>
              {t(
                ssh.auth === "key"
                  ? "conn.ssh.passphrase"
                  : "conn.ssh.password",
              )}
            </span>
            <input
              type="password"
              autoComplete="new-password"
              value={sshSecret}
              disabled={clearSshSecret}
              placeholder={sshSecretHint(
                ssh.auth === "key" ? t("conn.ssh.passphraseOptional") : "",
              )}
              onChange={(e) => setSshSecret(e.target.value)}
            />
          </label>
          {!isNew && storedSsh && (
            <label className="check">
              <input
                type="checkbox"
                checked={clearSshSecret}
                onChange={(e) => setClearSshSecret(e.target.checked)}
              />
              {t("conn.ssh.secretClear")}
            </label>
          )}
          <label className="check">
            <input
              type="checkbox"
              checked={ssh.verifyHostKey}
              onChange={(e) => setSsh({ verifyHostKey: e.target.checked })}
            />
            {t("conn.ssh.verify")}
          </label>
          {ssh.verifyHostKey && (
            <div className="field">
              <span>{t("conn.ssh.hostKey")}</span>
              {ssh.hostKey ? (
                <div className="field-row">
                  <code className="host-key">{ssh.hostKey}</code>
                  <button
                    type="button"
                    className="btn"
                    onClick={() => setSsh({ hostKey: null })}
                  >
                    {t("conn.ssh.forget")}
                  </button>
                </div>
              ) : (
                <span className="muted">{t("conn.ssh.hostKeyNone")}</span>
              )}
            </div>
          )}
          <p className="hint">{t("conn.ssh.noTls")}</p>
        </div>
      )}
      <div className="field">
        <label htmlFor={hostId}>{t("conn.field.host")}</label>
        <div className="field-row">
          <input
            id={hostId}
            type="text"
            required
            value={form.host}
            placeholder={
              ssh
                ? t("conn.hint.hostViaSsh")
                : form.srv
                  ? "cluster0.example.net"
                  : "127.0.0.1"
            }
            onChange={(e) => set("host", e.target.value)}
          />
          <input
            type="number"
            className="port"
            aria-label={t("conn.field.port")}
            title={t("conn.field.port")}
            required
            min={1}
            max={65535}
            value={form.port || ""}
            onChange={(e) => set("port", e.target.valueAsNumber || 0)}
          />
        </div>
      </div>
      <label className="field">
        <span>{t("conn.field.username")}</span>
        <input
          type="text"
          autoComplete="off"
          value={form.username ?? ""}
          placeholder={
            form.kind === "redis" ? t("conn.hint.userOptional") : "root"
          }
          onChange={(e) => set("username", e.target.value)}
        />
      </label>
      <label className="field">
        <span>{t("conn.field.password")}</span>
        <input
          type="password"
          autoComplete="new-password"
          value={password}
          disabled={clearPassword}
          placeholder={
            isNew
              ? ""
              : secrets === null || secrets.password
                ? t("conn.password.keep")
                : t("conn.password.unset")
          }
          onChange={(e) => setPassword(e.target.value)}
        />
      </label>
      {!isNew && (secrets === null || secrets.password) && (
        <label className="check">
          <input
            type="checkbox"
            checked={clearPassword}
            onChange={(e) => setClearPassword(e.target.checked)}
          />
          {t("conn.password.clear")}
        </label>
      )}
      <label className="field">
        <span>{t("conn.field.database")}</span>
        <input
          type="text"
          value={form.database ?? ""}
          placeholder={t(DATABASE_HINT[form.kind])}
          onChange={(e) => set("database", e.target.value)}
        />
      </label>
      {form.kind === "mongodb" && (
        <label className="field" title={t("mongoshell.authDbTip")}>
          <span>{t("mongoshell.authDb")}</span>
          <input
            type="text"
            value={form.authDatabase ?? ""}
            placeholder={t("mongoshell.authDbHint")}
            onChange={(e) => set("authDatabase", e.target.value)}
          />
        </label>
      )}
      <div className="checks">
        <label className="check">
          <input
            type="checkbox"
            checked={form.tls}
            disabled={ssh !== null}
            onChange={(e) => set("tls", e.target.checked)}
          />
          {t("conn.tls")}
        </label>
        {form.kind === "mongodb" && (
          <label className="check">
            <input
              type="checkbox"
              checked={form.srv}
              disabled={ssh !== null}
              onChange={(e) => set("srv", e.target.checked)}
            />
            {t("conn.srv")}
          </label>
        )}
      </div>

      <h3 className="modal-section">{t("conn.protect.section")}</h3>
      <label className="check">
        <input
          type="checkbox"
          checked={form.production}
          onChange={(e) => set("production", e.target.checked)}
        />
        {t("conn.protect.production")}
      </label>
      <p className="hint">{t("conn.protect.productionHint")}</p>
      <label className="check">
        <input
          type="checkbox"
          checked={form.readOnly}
          onChange={(e) => set("readOnly", e.target.checked)}
        />
        {t("conn.protect.readOnly")}
      </label>
      <p className="hint">{t("conn.protect.readOnlyHint")}</p>
      <label className="check">
        <input
          type="checkbox"
          checked={recordsHistory(history, form.production)}
          onChange={(e) => setHistory(e.target.checked)}
        />
        {t("history.record")}
      </label>
      <p className="hint">{t("history.recordHint")}</p>

      {trust && (
        <div
          className="notice-box trust-box"
          role="alertdialog"
          ref={revealOnce}
        >
          <strong>{t("conn.ssh.trustTitle", { host: ssh?.host ?? "" })}</strong>
          <p className="trust-text">
            {t("conn.ssh.trustText", { host: ssh?.host ?? "" })}
          </p>
          <code className="host-key">{trust.fingerprint}</code>
          <div className="trust-actions">
            <button
              type="button"
              className="btn primary"
              onClick={() => trust.answer(true)}
            >
              {t("conn.ssh.trust")}
            </button>
            <button
              type="button"
              className="btn"
              onClick={() => trust.answer(false)}
            >
              {t("common.cancel")}
            </button>
          </div>
        </div>
      )}
      {error && <ErrorBox error={error} />}
      {notice && (
        <div className="notice-box" role="status">
          {notice}
        </div>
      )}
    </Modal>
  );
}
