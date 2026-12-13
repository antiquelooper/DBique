import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import type { PromptField } from "../lib/host";
import { type TextKey, useT } from "../lib/i18n";
import type { AppError, ErrorKind } from "../lib/types";
import { toAppError } from "../lib/util";
import { Icon } from "./Icon";
import { WindowControls } from "./WindowControls";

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
  icon,
  closeButton = true,
}: {
  title: string;
  onClose: () => void;
  onSubmit: () => void;
  actions: ReactNode;
  children: ReactNode;
  /** Extra class on the <dialog>, e.g. "wide". */
  className?: string;
  /** A tile before the title: the warning mark of a destructive confirm. */
  icon?: ReactNode;
  /** The × in the header. A confirm has none: its Cancel button is the way out. */
  closeButton?: boolean;
}) {
  const t = useT();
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
        <header className="modal-head">
          {icon && (
            <span className="modal-tile" aria-hidden="true">
              {icon}
            </span>
          )}
          <h2 id={titleId}>{title}</h2>
        </header>
        <div className="modal-body">{children}</div>
        <footer className="modal-actions">{actions}</footer>
        {closeButton && (
          // Last in the DOM and out of the tab order: showModal() focuses the first focusable
          // element, which must stay the first field. Esc and Cancel close the dialog too.
          <button
            type="button"
            className="icon-btn modal-close"
            tabIndex={-1}
            aria-label={t("common.close")}
            title={t("common.close")}
            onClick={() => ref.current?.close()}
          >
            <Icon name="close" />
          </button>
        )}
      </form>
      {/* showModal() makes the page inert, the app's title bar with it: this strip over the top
          row keeps the window movable and its buttons usable while the dialog is open. */}
      <div className="modal-titlebar" data-tauri-drag-region="deep">
        <WindowControls />
      </div>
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
    <label className="field stack type-confirm">
      <span>
        {t("common.typeToConfirm")
          .split("{name}")
          .flatMap((part, i) =>
            i === 0 ? [part] : [<code key="name">{name}</code>, part],
          )}
      </span>
      <span className="type-confirm-input">
        <input
          type="text"
          value={value}
          // biome-ignore lint/a11y/noAutofocus: the field that was just asked for.
          autoFocus={focus}
          spellCheck={false}
          autoComplete="off"
          placeholder={name}
          onChange={(e) => onChange(e.target.value)}
        />
        {value === name && (
          <span className="type-confirm-ok" aria-hidden="true">
            <Icon name="check" />
          </span>
        )}
      </span>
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
      className="confirm"
      closeButton={false}
      icon={danger ? <Icon name="alert" /> : undefined}
      onClose={onClose}
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn ghost" onClick={onClose}>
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
  validate,
  onSubmit,
  onClose,
}: {
  title: string;
  message?: ReactNode;
  fields: PromptField[];
  submitLabel?: string;
  validate?: (values: Record<string, string>) => string | null;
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
  const [problem, setProblem] = useState<string | null>(null);
  const missing = fields.some((f) => f.required && !values[f.name]?.trim());
  const set = (name: string, value: string) => {
    setProblem(null);
    setValues((v) => ({ ...v, [name]: value }));
  };
  const baseId = useId();
  return (
    <Modal
      title={title}
      onClose={onClose}
      onSubmit={() => {
        if (missing) return;
        const found = validate?.(values) ?? null;
        if (found) setProblem(found);
        else onSubmit(values);
      }}
      actions={
        <>
          <button type="button" className="btn ghost" onClick={onClose}>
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
      {problem && <ErrorBox error={{ kind: "invalid", message: problem }} />}
    </Modal>
  );
}
