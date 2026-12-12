import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import type { PromptField } from "../lib/host";
import { type TextKey, useT } from "../lib/i18n";
import type { AppError, ErrorKind } from "../lib/types";
import { toAppError } from "../lib/util";

const ERROR_TITLE: Record<ErrorKind, TextKey> = {
  connection: "common.err.connection",
  query: "common.err.query",
  notFound: "common.err.notFound",
  invalid: "common.err.invalid",
  ai: "common.err.ai",
  internal: "common.err.internal",
};

export function ErrorBox({ error }: { error: AppError }) {
  const t = useT();
  return (
    <div className="error-box" role="alert">
      <strong>{t(ERROR_TITLE[error.kind] ?? "common.err.internal")}</strong>
      <span>{error.message}</span>
    </div>
  );
}

/** Native modal <dialog>: focus trap, Esc and backdrop come from the platform. */
export function Modal({
  title,
  onClose,
  onSubmit,
  actions,
  children,
  className = "",
}: {
  title: string;
  onClose: () => void;
  onSubmit: () => void;
  actions: ReactNode;
  children: ReactNode;
  /** Extra class on the <dialog>, e.g. "wide". */
  className?: string;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  useEffect(() => {
    // StrictMode runs effects twice; showModal() on an open dialog throws in older WebViews.
    if (ref.current && !ref.current.open) ref.current.showModal();
  }, []);
  return (
    <dialog
      ref={ref}
      className={`modal ${className}`}
      aria-labelledby={titleId}
      onClose={onClose}
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          onSubmit();
        }}
      >
        <h2 id={titleId}>{title}</h2>
        <div className="modal-body">{children}</div>
        <footer className="modal-actions">{actions}</footer>
      </form>
    </dialog>
  );
}

/** The row that asks for `name` to be typed before a destructive button works. */
export function TypeToConfirm({
  name,
  value,
  onChange,
  focus = false,
}: {
  name: string;
  value: string;
  onChange: (text: string) => void;
  /** Takes the keyboard: for a dialog whose only field this is. */
  focus?: boolean;
}) {
  const t = useT();
  return (
    // Its own full-width row: the name to type reads as an instruction, not a field label.
    <label className="field stack">
      <span>
        {t("common.typeToConfirm")
          .split("{name}")
          .flatMap((part, i) =>
            i === 0 ? [part] : [<code key="name">{name}</code>, part],
          )}
      </span>
      <input
        type="text"
        value={value}
        // biome-ignore lint/a11y/noAutofocus: the field that was just asked for.
        autoFocus={focus}
        spellCheck={false}
        autoComplete="off"
        onChange={(e) => onChange(e.target.value)}
      />
    </label>
  );
}

export function ConfirmDialog({
  title,
  message,
  confirmLabel,
  typed,
  danger = true,
  onConfirm,
  onClose,
}: {
  title: string;
  message: ReactNode;
  confirmLabel: string;
  /** The user must type exactly this before the confirm button works. */
  typed?: string;
  danger?: boolean;
  onConfirm: () => Promise<void>;
  onClose: () => void;
}) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<AppError | null>(null);
  const [text, setText] = useState("");
  const matches = typed === undefined || text === typed;
  const submit = async () => {
    if (!matches) return;
    setBusy(true);
    setError(null);
    try {
      await onConfirm();
      onClose();
    } catch (e) {
      setError(toAppError(e));
      setBusy(false);
    }
  };
  return (
    <Modal
      title={title}
      onClose={onClose}
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button
            type="submit"
            className={danger ? "btn danger" : "btn primary"}
            disabled={busy || !matches}
          >
            {confirmLabel}
          </button>
        </>
      }
    >
      <div className="modal-text">{message}</div>
      {typed !== undefined && (
        <TypeToConfirm name={typed} value={text} onChange={setText} focus />
      )}
      {error && <ErrorBox error={error} />}
    </Modal>
  );
}

/** Asks for a few values (host.prompt). Field values come back by name; checkboxes as "true"/"false". */
export function PromptDialog({
  title,
  message,
  fields,
  submitLabel,
  onSubmit,
  onClose,
}: {
  title: string;
  message?: ReactNode;
  fields: PromptField[];
  submitLabel?: string;
  onSubmit: (values: Record<string, string>) => void;
  onClose: () => void;
}) {
  const t = useT();
  const [values, setValues] = useState<Record<string, string>>(() =>
    Object.fromEntries(
      fields.map((f) => [
        f.name,
        f.value ??
          (f.type === "checkbox"
            ? "false"
            : f.type === "select"
              ? (f.options?.[0]?.value ?? "")
              : ""),
      ]),
    ),
  );
  const missing = fields.some((f) => f.required && !values[f.name]?.trim());
  const set = (name: string, value: string) =>
    setValues((v) => ({ ...v, [name]: value }));
  const baseId = useId();
  return (
    <Modal
      title={title}
      onClose={onClose}
      onSubmit={() => !missing && onSubmit(values)}
      actions={
        <>
          <button type="button" className="btn" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button type="submit" className="btn primary" disabled={missing}>
            {submitLabel ?? t("common.ok")}
          </button>
        </>
      }
    >
      {message && <div className="modal-text">{message}</div>}
      {fields.map((f, i) => {
        const id = `${baseId}-${i}`;
        const common = {
          id,
          value: values[f.name],
          placeholder: f.placeholder,
          required: f.required,
          autoFocus: i === 0,
          spellCheck: false,
          autoComplete: f.type === "password" ? "off" : undefined,
        };
        if (f.type === "checkbox") {
          return (
            <label key={f.name} className="check">
              <input
                type="checkbox"
                checked={values[f.name] === "true"}
                onChange={(e) => set(f.name, String(e.target.checked))}
              />
              {f.label}
            </label>
          );
        }
        return (
          <div
            key={f.name}
            className={f.type === "textarea" ? "field top" : "field"}
          >
            <label htmlFor={id}>{f.label}</label>
            {f.type === "textarea" ? (
              <textarea
                {...common}
                rows={6}
                onChange={(e) => set(f.name, e.target.value)}
              />
            ) : f.type === "select" ? (
              <select
                id={id}
                value={values[f.name]}
                // biome-ignore lint/a11y/noAutofocus: the first field of a dialog that just opened.
                autoFocus={i === 0}
                onChange={(e) => set(f.name, e.target.value)}
              >
                {f.options?.map((o) => (
                  <option key={o.value} value={o.value}>
                    {o.label}
                  </option>
                ))}
              </select>
            ) : (
              <input
                {...common}
                type={f.type ?? "text"}
                onChange={(e) => set(f.name, e.target.value)}
              />
            )}
          </div>
        );
      })}
    </Modal>
  );
}
