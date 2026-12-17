import { useEffect, useId, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { api } from "../../lib/api";
import { recordsHistory } from "../../lib/history";
import { type TextKey, useT } from "../../lib/i18n";
import { NEW_SSH, withSshRoute } from "../../lib/sshRoute";
import type {
  AppError,
  Connection,
  ConnectionSecrets,
  Folder,
  Kind,
  SshTunnel,
} from "../../lib/types";
import {
  attachName,
  DEFAULT_PORT,
  folderOptions,
  KIND_LABEL,
  toAppError,
} from "../../lib/util";
import { EngineIcon, Icon, type IconName } from "../Icon";
import { ErrorBox, Modal } from "../Modal";

// A stable ref callback runs once, when the element mounts: the dialog body scrolls, so the trust
// question with its buttons is brought into view as it appears (not on every later render).
const revealOnce = (el: HTMLElement | null) =>
  el?.scrollIntoView({ block: "nearest" });

// showModal() focuses the first focusable element (the section list) unless one has the
// autofocus attribute, which React's autoFocus prop never writes; the Name field gets it here.
const autofocus = (el: HTMLElement | null) => el?.setAttribute("autofocus", "");

const KINDS = Object.keys(DEFAULT_PORT) as Kind[];

const DATABASE_HINT: Record<Exclude<Kind, "sqlite">, TextKey> = {
  mysql: "conn.hint.mysql",
  postgres: "conn.hint.postgres",
  mongodb: "conn.hint.mongodb",
  redis: "conn.hint.redis",
};

/** One setting that is either on or off: its name and a line on what it does, the switch at the end. */
function SwitchRow({
  label,
  hint,
  note,
  checked,
  disabled,
  onChange,
}: {
  label: string;
  hint: string;
  /** More under the hint, e.g. a consequence in red. */
  note?: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (on: boolean) => void;
}) {
  return (
    <label className="switch-row">
      <span className="switch-text">
        <span className="switch-label">{label}</span>
        <span className="switch-desc">{hint}</span>
        {note && <span className="switch-desc danger">{note}</span>}
      </span>
      <input
        type="checkbox"
        className="switch"
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
      />
    </label>
  );
}

type Tab = "general" | "ssh" | "options";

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
  openTransactions,
  onSaved,
}: {
  /** null = new connection, created in `folderId`. */
  conn: Connection | null;
  folderId: string | null;
  folders: Folder[];
  onClose: () => void;
  /** Tabs of the connection holding a transaction open: saving ends the connection's sessions, which rolls them back. */
  openTransactions?: () => number;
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
  // The warning about open transactions was shown: the next Save goes through.
  const [warned, setWarned] = useState(false);
  // The user's choice for query history; null: never chose, so on. Production never records.
  const [history, setHistory] = useState<boolean | null>(null);
  // Statements recorded so far: saving as Production deletes them.
  const [recorded, setRecorded] = useState(0);
  const hostId = useId();
  const engineId = useId();
  const fileId = useId();
  const sshAuthId = useId();
  const tabsId = useId();
  const [tab, setTab] = useState<Tab>("general");
  // The tunnel last switched off: its fields stay on show (disabled) and come back when it is on again.
  const [lastSsh, setLastSsh] = useState<SshTunnel | null>(null);
  const mainRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (conn) {
      api.connectionSecrets(conn.id).then(setSecrets, () => {});
      api.historyEnabled(conn.id).then(setHistory, () => {});
      api.historyList(conn.id).then(
        (l) => setRecorded(l.length),
        () => {},
      );
    }
  }, [conn]);

  // A required field in a hidden section cannot show its message: open that section, then report it again.
  useEffect(() => {
    const main = mainRef.current;
    if (!main) return;
    let handled = false;
    const onInvalid = (e: Event) => {
      // Only the first invalid field of a check decides; the rest fire in the same task.
      if (handled) return;
      handled = true;
      setTimeout(() => {
        handled = false;
      });
      const field = e.target as HTMLInputElement;
      const hidden = field.closest<HTMLElement>(".conn-pane.off");
      if (!hidden) return;
      flushSync(() => setTab(hidden.dataset.tab as Tab));
      setTimeout(() => field.reportValidity());
    };
    main.addEventListener("invalid", onInvalid, true);
    return () => main.removeEventListener("invalid", onInvalid, true);
  }, []);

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

  const sqlite = form.kind === "sqlite";
  // Values of the other engines stay in the form while SQLite is picked, so switching back finds
  // them; the backend drops them from a SQLite connection when it saves.
  const payload = (): Connection => ({
    ...form,
    name: form.name.trim(),
    host: form.host.trim(),
    username: form.username?.trim() || null,
    database: form.database?.trim() || null,
    srv: form.kind === "mongodb" && form.srv,
    authDatabase:
      form.kind === "mongodb" ? form.authDatabase?.trim() || null : null,
    file: sqlite ? form.file?.trim() || null : null,
    attached: sqlite
      ? (form.attached ?? []).map((a) => ({ ...a, schema: a.schema.trim() }))
      : [],
    // A file has no tunnel: none to test, trust or save.
    ssh:
      form.ssh && !sqlite
        ? {
            ...form.ssh,
            host: form.ssh.host.trim(),
            username: form.ssh.username.trim(),
          }
        : null,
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
    // The question lives in the SSH pane: open it (same render) so it can be scrolled into view.
    const yes = await new Promise<boolean>((answer) => {
      setTab("ssh");
      setTrust({ fingerprint, answer });
    });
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
    // Saving ends the connection's sessions and with them the transactions tabs keep open:
    // say so once before it does.
    const open = isNew || warned ? 0 : (openTransactions?.() ?? 0);
    if (open > 0) {
      setWarned(true);
      setError({
        kind: "invalid",
        message:
          open === 1
            ? t("pgsession.saveEndsOne")
            : t("pgsession.saveEnds", { n: open }),
      });
      return;
    }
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

  const chooseCa = async () => {
    try {
      const path = await api.pickTlsCa();
      if (path) set("tlsCaFile", path);
    } catch (e) {
      setError(toAppError(e));
    }
  };

  /** Puts a SQLite file in; an empty name becomes the file's name without its extension. */
  const takeFile = (path: string) =>
    setForm((f) => ({
      ...f,
      file: path,
      name:
        f.name.trim() || path.replace(/^.*[\\/]/, "").replace(/\.[^.]*$/, ""),
    }));

  const chooseFile = async (create: boolean) => {
    try {
      const path = await api.pickSqliteFile(create);
      if (path) takeFile(path);
    } catch (e) {
      setError(toAppError(e));
    }
  };

  const attached = form.attached ?? [];

  const attachFile = async () => {
    try {
      const path = await api.pickSqliteFile(false);
      if (!path) return;
      setForm((f) => {
        const list = f.attached ?? [];
        const schema = attachName(
          path,
          list.map((a) => a.schema),
        );
        return { ...f, attached: [...list, { file: path, schema }] };
      });
    } catch (e) {
      setError(toAppError(e));
    }
  };

  const ssh = form.ssh;
  // What the SSH pane shows: the live tunnel, else the one switched off, else empty fields.
  const sv = ssh ?? lastSsh ?? NEW_SSH;
  const storedSsh = secrets?.ssh ?? !isNew;
  const sshSecretHint = (optionalHint: string) =>
    isNew
      ? optionalHint
      : secrets === null || secrets.ssh
        ? t("conn.ssh.secretKeep")
        : t("conn.ssh.secretUnset");
  const passwordHint = isNew
    ? ""
    : secrets === null || secrets.password
      ? t("conn.password.keep")
      : t("conn.password.unset");
  // The dot tells a section has something on while another one is open.
  const tabs: [Tab, TextKey, IconName, boolean][] = [
    ["general", "conn.tab.general", "database", false],
    ["ssh", "conn.tab.ssh", "key", !sqlite && ssh !== null],
    ["options", "conn.tab.options", "gear", form.production || form.readOnly],
  ];
  const pane = (id: Tab) => ({
    role: "tabpanel",
    "aria-labelledby": `${tabsId}-${id}`,
    "data-tab": id,
    className: tab === id ? "conn-pane" : "conn-pane off",
  });
  return (
    <Modal
      title={
        isNew
          ? t("conn.dialog.new")
          : t("conn.dialog.edit", { name: conn.name })
      }
      onClose={onClose}
      onSubmit={save}
      className="conn-dialog"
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
          {notice && (
            <span className="okline" role="status">
              <Icon name="done" />
              {notice}
            </span>
          )}
          <span className="spacer" />
          <button type="button" className="btn ghost" onClick={onClose}>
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
      <div
        className="settings-list conn-nav"
        role="tablist"
        aria-orientation="vertical"
      >
        {tabs.map(([id, label, icon, marked]) => (
          <button
            key={id}
            id={`${tabsId}-${id}`}
            type="button"
            role="tab"
            aria-selected={tab === id}
            className="nav-item"
            disabled={id === "ssh" && sqlite}
            title={id === "ssh" && sqlite ? t("conn.ssh.noSqlite") : undefined}
            onClick={() => setTab(id)}
          >
            <Icon name={icon} />
            {t(label)}
            {marked && <span className="nav-dot" aria-hidden="true" />}
          </button>
        ))}
      </div>
      {/* Only this side scrolls (an error below the fields); the section list stays. */}
      <div className="modal-body conn-main" ref={mainRef}>
        <div {...pane("general")}>
          <div className="fl">
            <span id={engineId}>{t("conn.field.engine")}</span>
            <div
              className="engines"
              role="radiogroup"
              aria-labelledby={engineId}
            >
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
                  <span className="engine-check" aria-hidden="true">
                    <Icon name="check" />
                  </span>
                </label>
              ))}
            </div>
          </div>
          <div className="form-grid">
            <label className="fl c4">
              <span>{t("conn.field.name")}</span>
              <input
                type="text"
                required
                ref={autofocus}
                value={form.name}
                placeholder="orders-primary"
                onChange={(e) => set("name", e.target.value)}
              />
            </label>
            <label className="fl c2">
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
            {form.kind === "sqlite" ? (
              <>
                <div className="fl c6">
                  <label htmlFor={fileId}>{t("conn.field.file")}</label>
                  <div className="field-row">
                    <input
                      id={fileId}
                      type="text"
                      required
                      spellCheck={false}
                      value={form.file ?? ""}
                      placeholder={t("conn.hint.file")}
                      title={form.file ?? undefined}
                      onChange={(e) => set("file", e.target.value)}
                      // A typed or pasted path names the connection too, once it is complete.
                      onBlur={(e) => {
                        const path = e.target.value.trim();
                        if (path) takeFile(path);
                      }}
                    />
                    <button
                      type="button"
                      className="btn"
                      title={t("conn.file.openTip")}
                      onClick={() => chooseFile(false)}
                    >
                      {t("conn.file.open")}
                    </button>
                    <button
                      type="button"
                      className="btn"
                      title={t("conn.file.newTip")}
                      onClick={() => chooseFile(true)}
                    >
                      {t("conn.file.new")}
                    </button>
                  </div>
                </div>
                <div className="fl c6">
                  <span>{t("conn.attach.title")}</span>
                  {attached.map((a, i) => (
                    <div
                      className="field-row"
                      // The same file may be attached twice; rows are controlled, so the position is the key.
                      // biome-ignore lint/suspicious/noArrayIndexKey: see above.
                      key={i}
                    >
                      <input
                        type="text"
                        readOnly
                        value={a.file}
                        aria-label={t("conn.attach.file")}
                        title={a.file}
                      />
                      <input
                        type="text"
                        className="attach-schema"
                        required
                        spellCheck={false}
                        value={a.schema}
                        aria-label={t("conn.attach.schema")}
                        placeholder={t("conn.attach.schema")}
                        onChange={(e) =>
                          set(
                            "attached",
                            attached.map((b, j) =>
                              j === i ? { ...b, schema: e.target.value } : b,
                            ),
                          )
                        }
                      />
                      <button
                        type="button"
                        className="btn"
                        onClick={() =>
                          set(
                            "attached",
                            attached.filter((_, j) => j !== i),
                          )
                        }
                      >
                        {t("conn.attach.remove")}
                      </button>
                    </div>
                  ))}
                  <div className="field-row">
                    <button
                      type="button"
                      className="btn"
                      title={t("conn.attach.addTip")}
                      onClick={attachFile}
                    >
                      {t("conn.attach.add")}
                    </button>
                  </div>
                </div>
                <p className="hint c6">{t("conn.attach.hint")}</p>
              </>
            ) : (
              <>
                <div className="fl c5">
                  <label
                    htmlFor={hostId}
                    title={ssh ? t("conn.hint.hostViaSsh") : undefined}
                  >
                    {t(ssh ? "conn.field.hostViaSsh" : "conn.field.host")}
                  </label>
                  <input
                    id={hostId}
                    type="text"
                    required
                    value={form.host}
                    placeholder={
                      form.srv ? "cluster0.example.net" : "127.0.0.1"
                    }
                    title={ssh ? t("conn.hint.hostViaSsh") : undefined}
                    onChange={(e) => set("host", e.target.value)}
                  />
                </div>
                <label className="fl c1">
                  <span>{t("conn.field.port")}</span>
                  <input
                    type="number"
                    title={t("conn.field.port")}
                    required
                    min={1}
                    max={65535}
                    value={form.port || ""}
                    onChange={(e) => set("port", e.target.valueAsNumber || 0)}
                  />
                </label>
                <label className="fl c3">
                  <span>{t("conn.field.username")}</span>
                  <input
                    type="text"
                    autoComplete="off"
                    value={form.username ?? ""}
                    placeholder={
                      form.kind === "redis"
                        ? t("conn.hint.userOptional")
                        : form.kind === "postgres"
                          ? "postgres"
                          : "root"
                    }
                    onChange={(e) => set("username", e.target.value)}
                  />
                </label>
                <label className="fl c3">
                  <span>{t("conn.field.password")}</span>
                  <input
                    type="password"
                    autoComplete="new-password"
                    value={password}
                    disabled={clearPassword}
                    placeholder={passwordHint}
                    title={passwordHint || undefined}
                    onChange={(e) => setPassword(e.target.value)}
                  />
                </label>
                {!isNew && (secrets === null || secrets.password) && (
                  <label className="check c6">
                    <input
                      type="checkbox"
                      checked={clearPassword}
                      onChange={(e) => setClearPassword(e.target.checked)}
                    />
                    {t("conn.password.clear")}
                  </label>
                )}
                <label className="fl c6">
                  <span>{t("conn.field.database")}</span>
                  <input
                    type="text"
                    value={form.database ?? ""}
                    placeholder={t(DATABASE_HINT[form.kind])}
                    onChange={(e) => set("database", e.target.value)}
                  />
                </label>
                {form.kind === "mongodb" && (
                  <label className="fl c6" title={t("mongoshell.authDbTip")}>
                    <span>{t("mongoshell.authDb")}</span>
                    <input
                      type="text"
                      value={form.authDatabase ?? ""}
                      placeholder={t("mongoshell.authDbHint")}
                      onChange={(e) => set("authDatabase", e.target.value)}
                    />
                  </label>
                )}
                <div className="checks c6">
                  <label className="check">
                    <input
                      type="checkbox"
                      checked={form.tls}
                      onChange={(e) => set("tls", e.target.checked)}
                    />
                    {t("conn.tls")}
                  </label>
                  {form.kind === "mongodb" && (
                    <label
                      className="check"
                      title={ssh ? t("conn.ssh.noSrv") : undefined}
                    >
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
                {form.tls && (
                  <>
                    <div className="fl c6">
                      <span>{t("conn.tls.ca")}</span>
                      <div className="field-row">
                        <input
                          type="text"
                          readOnly
                          disabled={form.tlsSkipVerify}
                          value={form.tlsCaFile ?? ""}
                          placeholder={t("conn.tls.caNone")}
                          aria-label={t("conn.tls.ca")}
                          title={form.tlsCaFile ?? undefined}
                        />
                        <button
                          type="button"
                          className="btn"
                          disabled={form.tlsSkipVerify}
                          onClick={chooseCa}
                        >
                          {t("conn.ssh.choose")}
                        </button>
                        {form.tlsCaFile && (
                          <button
                            type="button"
                            className="btn"
                            disabled={form.tlsSkipVerify}
                            onClick={() => set("tlsCaFile", null)}
                          >
                            {t("conn.tls.caClear")}
                          </button>
                        )}
                      </div>
                    </div>
                    <label className="check c6">
                      <input
                        type="checkbox"
                        checked={form.tlsSkipVerify ?? false}
                        onChange={(e) => set("tlsSkipVerify", e.target.checked)}
                      />
                      <span className="danger">{t("conn.tls.skipVerify")}</span>
                    </label>
                    {form.tlsSkipVerify && (
                      <p className="hint c6">{t("conn.tls.skipVerifyHint")}</p>
                    )}
                  </>
                )}
              </>
            )}
          </div>
        </div>

        <div {...pane("ssh")}>
          <SwitchRow
            label={t("conn.ssh.use")}
            hint={t("conn.ssh.useHint")}
            checked={ssh !== null}
            onChange={(on) => {
              if (!on) setLastSsh(form.ssh);
              setForm((f) => withSshRoute(f, on, lastSsh));
            }}
          />
          <fieldset className="ssh-fields" disabled={!ssh || sqlite}>
            <div className="form-grid">
              <label className="fl c5">
                <span>{t("conn.ssh.host")}</span>
                <input
                  type="text"
                  required
                  value={sv.host}
                  placeholder="bastion.example.com"
                  onChange={(e) => setSsh({ host: e.target.value })}
                />
              </label>
              <label className="fl c1">
                <span>{t("conn.field.port")}</span>
                <input
                  type="number"
                  title={t("conn.field.port")}
                  required
                  min={1}
                  max={65535}
                  value={sv.port || ""}
                  onChange={(e) =>
                    setSsh({ port: e.target.valueAsNumber || 0 })
                  }
                />
              </label>
              <label className="fl c3">
                <span>{t("conn.ssh.user")}</span>
                <input
                  type="text"
                  required
                  autoComplete="off"
                  value={sv.username}
                  onChange={(e) => setSsh({ username: e.target.value })}
                />
              </label>
              <div className="fl c3">
                <span id={`${sshAuthId}-label`}>{t("conn.ssh.auth")}</span>
                <div
                  className="checks"
                  role="radiogroup"
                  aria-labelledby={`${sshAuthId}-label`}
                >
                  {(["password", "key"] as const).map((auth) => (
                    <label key={auth} className="check">
                      <input
                        type="radio"
                        name={sshAuthId}
                        checked={sv.auth === auth}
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
              {sv.auth === "key" && (
                <div className="fl c6">
                  <span>{t("conn.ssh.keyFile")}</span>
                  <div className="field-row">
                    <input
                      type="text"
                      readOnly
                      required
                      value={sv.keyPath ?? ""}
                      placeholder={t("conn.ssh.keyNone")}
                      aria-label={t("conn.ssh.keyFile")}
                      title={sv.keyPath ?? undefined}
                    />
                    <button type="button" className="btn" onClick={chooseKey}>
                      {t("conn.ssh.choose")}
                    </button>
                  </div>
                </div>
              )}
              <label className="fl c6">
                <span>
                  {t(
                    sv.auth === "key"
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
                    sv.auth === "key" ? t("conn.ssh.passphraseOptional") : "",
                  )}
                  onChange={(e) => setSshSecret(e.target.value)}
                />
              </label>
              {!isNew && storedSsh && (
                <label className="check c6">
                  <input
                    type="checkbox"
                    checked={clearSshSecret}
                    onChange={(e) => setClearSshSecret(e.target.checked)}
                  />
                  {t("conn.ssh.secretClear")}
                </label>
              )}
            </div>
            <SwitchRow
              label={t("conn.ssh.verify")}
              hint={t("conn.ssh.verifyHint")}
              checked={sv.verifyHostKey}
              onChange={(on) => setSsh({ verifyHostKey: on })}
            />
            {sv.verifyHostKey && sv.hostKey && (
              <div className="field-row host-key-row">
                <code className="host-key">{sv.hostKey}</code>
                <button
                  type="button"
                  className="btn"
                  onClick={() => setSsh({ hostKey: null })}
                >
                  {t("conn.ssh.forget")}
                </button>
              </div>
            )}
          </fieldset>
          {trust && (
            <div
              className="notice-box trust-box"
              role="alertdialog"
              ref={revealOnce}
            >
              <strong>
                {t("conn.ssh.trustTitle", { host: ssh?.host ?? "" })}
              </strong>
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
        </div>

        <div {...pane("options")}>
          <SwitchRow
            label={t("conn.protect.production")}
            hint={t("conn.protect.productionHint")}
            checked={form.production}
            onChange={(on) => set("production", on)}
          />
          <SwitchRow
            label={t("conn.protect.readOnly")}
            hint={t("conn.protect.readOnlyHint")}
            checked={form.readOnly}
            onChange={(on) => set("readOnly", on)}
          />
          <SwitchRow
            label={t("history.record")}
            hint={t(
              form.production
                ? "history.recordProduction"
                : "history.recordHint",
            )}
            note={
              form.production && recorded > 0
                ? t("history.productionDeletes", { n: recorded })
                : undefined
            }
            checked={recordsHistory(history, form.production)}
            disabled={form.production}
            onChange={setHistory}
          />
        </div>
        {error && (
          <div ref={revealOnce}>
            <ErrorBox error={error} />
          </div>
        )}
      </div>
    </Modal>
  );
}
