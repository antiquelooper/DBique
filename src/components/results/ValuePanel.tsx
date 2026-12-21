import Editor from "@monaco-editor/react";
import type { editor } from "monaco-editor/editor";
import { useEffect, useMemo, useState } from "react";
import type { PanelFont } from "../../lib/fonts";
import { locale, t, useLang, useT } from "../../lib/i18n";
import { useDark } from "../../lib/theme";
import { editorFamily, editorTheme } from "../../monaco";
import { Icon, IconButton } from "../Icon";
import { Splitter } from "../Splitter";
import { keepsNumbers } from "./jsonNumbers";

/** The panel's width limits; the app stores the chosen width. */
export const VALUE_PANEL = { initial: 340, min: 180, max: 1000 };

/** Bytes of a binary value shown as hex at most; the rest is only counted. */
const DUMP_BYTES = 64 << 10;
const BYTES_PER_LINE = 16;

/** What the panel shows for one cell. */
export interface Shown {
  text: string;
  language: "json" | "plaintext";
  /** Wrap long lines; a hex dump keeps its columns instead. */
  wrap: boolean;
  /** Size line: characters, or bytes of a binary value. */
  note: string;
  /** What Copy puts on the clipboard. */
  copy: string;
}

/** Classic hex dump (offset, 16 bytes, ASCII) of `0x…` text. */
function hexDump(hex: string, limit = DUMP_BYTES): string {
  const digits = hex.slice(2);
  const bytes = Math.min(digits.length >> 1, limit);
  const lines: string[] = [];
  for (let at = 0; at < bytes; at += BYTES_PER_LINE) {
    const row: number[] = [];
    for (let i = at; i < Math.min(at + BYTES_PER_LINE, bytes); i++) {
      row.push(Number.parseInt(digits.slice(i * 2, i * 2 + 2), 16));
    }
    const cells = row.map((b) => b.toString(16).padStart(2, "0"));
    const ascii = row.map((b) =>
      b >= 0x20 && b < 0x7f ? String.fromCharCode(b) : ".",
    );
    lines.push(
      `${at.toString(16).padStart(8, "0")}  ${cells.join(" ").padEnd(BYTES_PER_LINE * 3 - 1)}  ${ascii.join("")}`,
    );
  }
  return lines.join("\n");
}

/** The object or array that `text` holds as JSON, if it holds one. */
export function jsonObject(text: string): object | undefined {
  if (!/^\s*[[{]/.test(text)) return undefined;
  try {
    const parsed: unknown = JSON.parse(text);
    return typeof parsed === "object" && parsed !== null ? parsed : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Objects, arrays and text that holds a JSON object or array are pretty-printed; null has no view.
 * JSON text keeps its original form when pretty-printing would change a number, and Copy always
 * gives the cell's own text.
 */
export function describe(value: unknown, binary: boolean): Shown | null {
  if (value === null || value === undefined) return null;
  if (
    binary &&
    typeof value === "string" &&
    /^0x([0-9a-f]{2})*$/i.test(value)
  ) {
    const size = (value.length - 2) / 2;
    return {
      text: hexDump(value),
      language: "plaintext",
      wrap: false,
      note:
        size > DUMP_BYTES
          ? t("results.valueBinaryCut", {
              size: size.toLocaleString(locale()),
              shown: DUMP_BYTES.toLocaleString(locale()),
            })
          : t("results.valueBinary", { size: size.toLocaleString(locale()) }),
      copy: value,
    };
  }
  const json =
    typeof value === "object"
      ? value
      : typeof value === "string"
        ? jsonObject(value)
        : undefined;
  const pretty = json ? JSON.stringify(json, null, 2) : String(value);
  const text =
    typeof value === "string" && json && !keepsNumbers(value, pretty)
      ? value
      : pretty;
  return {
    text,
    language: json ? "json" : "plaintext",
    wrap: true,
    note: t("results.valueChars", {
      n: text.length.toLocaleString(locale()),
    }),
    copy: typeof value === "string" ? value : text,
  };
}

/** Options for the read-only viewer: wrapped text, folding for JSON, no editor chrome. */
function options(
  family: string,
  size: number,
  wrap: boolean,
): editor.IStandaloneEditorConstructionOptions {
  return {
    readOnly: true,
    domReadOnly: true,
    minimap: { enabled: false },
    scrollBeyondLastLine: false,
    automaticLayout: true,
    wordWrap: wrap ? "on" : "off",
    folding: true,
    lineNumbers: "off",
    renderLineHighlight: "none",
    padding: { top: 6, bottom: 6 },
    fontSize: size,
    fontFamily: editorFamily(family),
  };
}

/**
 * Side panel of the focused cell's whole value: JSON pretty-printed with folding,
 * long text wrapped, binary as a hex dump with its size. It follows the grid's focus.
 */
export function ValuePanel({
  column,
  value,
  binary,
  font,
  width,
  onResize,
  onClose,
}: {
  /** The focused cell's column name; undefined when no cell is focused. */
  column?: string;
  value: unknown;
  /** The cell is a binary column's `0x…` text. */
  binary: boolean;
  font: PanelFont;
  width: number;
  onResize: (width: number) => void;
  onClose: () => void;
}) {
  const t = useT();
  const dark = useDark();
  const [copied, setCopied] = useState(false);
  const lang = useLang();
  // The grid re-renders on every selection and Find keystroke; parse and print only a new value.
  // biome-ignore lint/correctness/useExhaustiveDependencies: the size note is in the current language.
  const shown = useMemo(
    () => (column === undefined ? null : describe(value, binary)),
    [column, value, binary, lang],
  );
  const wrap = shown?.wrap ?? true;
  const editorOptions = useMemo(
    () => options(font.family, font.size, wrap),
    [font.family, font.size, wrap],
  );
  // The note under Copy fades back once another cell is focused.
  // biome-ignore lint/correctness/useExhaustiveDependencies: a new cell resets the "Copied" mark.
  useEffect(() => setCopied(false), [column, value]);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(timer);
  }, [copied]);
  return (
    <>
      <Splitter
        label={t("results.valueResize")}
        orientation="vertical"
        pane="after"
        size={width}
        onResize={onResize}
        {...VALUE_PANEL}
      />
      <aside className="value-panel" style={{ width }}>
        <header className="value-head">
          <strong className="value-title" title={column}>
            {column ?? t("results.value")}
          </strong>
          <span className="spacer" />
          <button
            type="button"
            className="btn compact"
            disabled={!shown}
            onClick={() => {
              if (!shown) return;
              void navigator.clipboard.writeText(shown.copy);
              setCopied(true);
            }}
          >
            <Icon name={copied ? "check" : "copy"} />
            {copied ? t("results.valueCopied") : t("common.copy")}
          </button>
          <IconButton
            icon="close"
            label={t("results.valueClose")}
            onClick={onClose}
          />
        </header>
        {shown ? (
          <>
            <div className="value-body">
              <Editor
                value={shown.text}
                language={shown.language}
                theme={editorTheme(dark)}
                options={editorOptions}
                loading={null}
              />
            </div>
            <div className="value-note">{shown.note}</div>
          </>
        ) : (
          <p className="placeholder value-empty">
            {column === undefined
              ? t("results.valueEmpty")
              : t("results.valueNull")}
          </p>
        )}
      </aside>
    </>
  );
}
