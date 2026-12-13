import type { ReactNode } from "react";
import type { PanelFont } from "./fonts";
import type { Label } from "./i18n";
import type { Connection, QueryResult } from "./types";

// What engine menus and panels may do in the app. App builds the one Host; menus and panels get it
// instead of growing TreeActions or Workspace props per feature.

export interface ConfirmOptions {
  title: string;
  message: ReactNode;
  /** Defaults to "OK". */
  confirmLabel?: string;
  /** The user must type exactly this (e.g. the database name) before confirming. */
  typed?: string;
  /** Red confirm button; defaults to true. */
  danger?: boolean;
}

export interface PromptField {
  name: string;
  label: string;
  /** Initial value; for a checkbox "true" or "false". */
  value?: string;
  placeholder?: string;
  /** Defaults to "text". "password" masks the input. */
  type?: "text" | "number" | "textarea" | "select" | "checkbox" | "password";
  /** For "select". */
  options?: { value: string; label: string }[];
  /** Submitting is blocked while a required field is blank. */
  required?: boolean;
}

export interface PromptOptions {
  title: string;
  message?: ReactNode;
  fields: PromptField[];
  /** Defaults to "OK". */
  submitLabel?: string;
  /** Checked on submit: a message keeps the dialog open and shows it, null lets the values through. */
  validate?: (values: Record<string, string>) => string | null;
}

/** A workspace tab showing a registered panel (src/components/panels). */
export interface PanelSpec {
  connId: string;
  db?: string;
  /** Registry key, e.g. "mysql.processlist". */
  panel: string;
  title: Label;
  /** Opening the same connection + panel + key again shows the open tab. Defaults to "". */
  key?: string;
  props?: Record<string, unknown>;
}

export interface Host {
  connections: Connection[];
  /** Adds text to the connection's shown (else most recent, else new) query tab, keeping what it has. Never runs it. */
  putQuery: (connId: string, text: string, db?: string) => void;
  /** Opens a new query tab holding `text`. Never runs it. */
  newQuery: (connId: string, text: string, db?: string) => void;
  /**
   * Opens a new query tab and runs `text` right away. Only for read-only queries the app itself
   * built (like a table's starter query); anything that writes goes through putQuery/newQuery.
   */
  runQuery: (
    connId: string,
    text: string,
    opts?: { db?: string; title?: string },
  ) => void;
  openPanel: (spec: PanelSpec) => void;
  /** Opens a Redis key's tab. `preview` opens it in the connection's preview tab (replaced by the next one) instead of a tab of its own. */
  openKey: (
    connId: string,
    db: string,
    key: string,
    type: string | null,
    opts?: { preview?: boolean },
  ) => void;
  /** Expands the sidebar's key tree to a Redis key and selects it; switches the sidebar to `db` first. */
  revealKey: (connId: string, db: string, key: string) => void;
  /** Opens the New key dialog of a Redis database. */
  newKey: (connId: string, db: string) => void;
  /** Resolves false when the user cancels. */
  confirm: (opts: ConfirmOptions) => Promise<boolean>;
  /** Field values by name (checkboxes "true"/"false"); null when the user cancels. */
  prompt: (opts: PromptOptions) => Promise<Record<string, string> | null>;
  notify: (text: string, tone?: "ok" | "error") => void;
  /** Runs a long job under a busy notice. `work` returns the success text, or null when the user backed out. `cancel` adds a Cancel button to the busy notice. */
  background: (
    busy: string,
    failed: string,
    work: () => Promise<string | null>,
    cancel?: () => Promise<unknown>,
  ) => Promise<void>;
  /** Copies to the clipboard and says so; `what` names it in the notice ("3 rows as CSV"). */
  copy: (text: string, what?: string) => void;
  /** Refetches a connection's tree listing, or one database's. */
  refresh: (connId: string, db?: string) => void;
  /** Redis keys were created, renamed or deleted: the tree refetches them. */
  keysChanged: (connId: string) => void;
  /** Opens the Compare dialog of a MySQL table or view; picking the other side opens a comparison tab. */
  compareTable: (connId: string, db: string, table: string) => void;
}

/** Right-click on the result grid. `row` is -1 on a column header. */
export interface GridMenuContext {
  conn: Connection;
  db?: string;
  /** The query text that produced `result`. */
  query: string;
  result: QueryResult;
  row: number;
  col: number;
  /** Selected row indexes, always including `row` (unless on a header). */
  rows: number[];
  /** Selected column indexes, always including `col`. */
  cols: number[];
  /** `rows` × `cols` is exactly the selection: a range of cells, not whole rows or columns. */
  range: boolean;
  host: Host;
}

/** Props of every registered panel. */
export interface PanelProps {
  conn: Connection;
  db?: string;
  props: Record<string, unknown>;
  /** False while another tab is shown: stop polling then. */
  active: boolean;
  host: Host;
  font: PanelFont;
  /** Tells the app whether the panel holds changes that are not applied; closing its tab asks first. */
  onDirty?: (dirty: boolean) => void;
}
