import { loader } from "@monaco-editor/react";
import * as monaco from "monaco-editor/editor";
import "monaco-editor/features/register.all";
import "monaco-editor/languages/definitions/javascript/register";
import "monaco-editor/languages/definitions/mysql/register";
import "monaco-editor/languages/features/json/register";
import EditorWorker from "monaco-editor/editor/editor.worker?worker";
import JsonWorker from "monaco-editor/language/json/json.worker?worker";
import {
  type Colors,
  currentColors,
  type Scheme,
  subscribeColors,
} from "./lib/colors";
import {
  type CompletionTarget,
  registerCompletion,
} from "./lib/complete/provider";
import { familyList } from "./lib/fonts";
import type { Kind } from "./lib/types";

// The CSP forbids the CDN that @monaco-editor/react loads from by default, so bundle Monaco and its workers.
self.MonacoEnvironment = {
  getWorker: (_id, label) =>
    label === "json" ? new JsonWorker() : new EditorWorker(),
};
loader.config({ monaco });

type Theme = monaco.editor.IStandaloneThemeData;

// Code colors from GitHub's light and dark themes, to match App.css's palette. Red and green
// stay out of the syntax: in this app they mean a change (added, deleted) or an outcome.
const LIGHT: Theme = {
  base: "vs",
  inherit: true,
  rules: [
    { token: "keyword", foreground: "8250df" },
    { token: "predefined", foreground: "953800" },
    { token: "string", foreground: "0a3069" },
    { token: "number", foreground: "0550ae" },
    { token: "comment", foreground: "6e7781", fontStyle: "italic" },
    { token: "operator", foreground: "1f2328" },
    { token: "type.identifier", foreground: "1f2328" },
    // The base themes color SQL tokens by their full name (`string.sql` red, `predefined.sql`
    // magenta, `operator.sql` gray), which beats the rules above; NOT, NULL, AND read as keywords.
    { token: "string.sql", foreground: "0a3069" },
    { token: "predefined.sql", foreground: "953800" },
    { token: "operator.sql", foreground: "8250df" },
  ],
  colors: {
    "editor.background": "#ffffff",
    "editor.foreground": "#1f2328",
    "editorLineNumber.foreground": "#8c959f",
    "editorLineNumber.activeForeground": "#1f2328",
    "editor.lineHighlightBackground": "#f6f8fa",
    "editor.selectionBackground": "#c6ddfa",
    "editor.inactiveSelectionBackground": "#e2ecfa",
    "editorCursor.foreground": "#1f2328",
    // GitHub's diff colors: a pale line tint, a deeper tint on the changed words.
    "diffEditor.insertedLineBackground": "#dafbe1",
    "diffEditor.insertedTextBackground": "#aceebb99",
    "diffEditor.removedLineBackground": "#ffebe9",
    "diffEditor.removedTextBackground": "#ffcecb99",
    "diffEditorGutter.insertedLineBackground": "#ccffd8",
    "diffEditorGutter.removedLineBackground": "#ffd7d5",
    "diffEditor.diagonalFill": "#d0d7de80",
  },
};
const DARK: Theme = {
  base: "vs-dark",
  inherit: true,
  rules: [
    { token: "keyword", foreground: "b083f0" },
    { token: "predefined", foreground: "f69d50" },
    { token: "string", foreground: "96d0ff" },
    { token: "number", foreground: "6cb6ff" },
    { token: "comment", foreground: "768390", fontStyle: "italic" },
    { token: "operator", foreground: "e6edf3" },
    { token: "identifier", foreground: "e6edf3" },
    { token: "string.sql", foreground: "96d0ff" },
    { token: "predefined.sql", foreground: "f69d50" },
    { token: "operator.sql", foreground: "b083f0" },
  ],
  colors: {
    "editor.background": "#0a0a0b",
    "editor.foreground": "#e6edf3",
    "editorLineNumber.foreground": "#52525b",
    "editorLineNumber.activeForeground": "#e6edf3",
    "editor.lineHighlightBackground": "#131315",
    "editor.selectionBackground": "#2e4a73",
    "editor.inactiveSelectionBackground": "#2a3a52",
    "editorCursor.foreground": "#e6edf3",
    "diffEditor.insertedLineBackground": "#46954a26",
    "diffEditor.insertedTextBackground": "#46954a66",
    "diffEditor.removedLineBackground": "#e5534b26",
    "diffEditor.removedTextBackground": "#e5534b66",
    "diffEditorGutter.insertedLineBackground": "#57ab5a4d",
    "diffEditorGutter.removedLineBackground": "#e5534b4d",
    "diffEditor.diagonalFill": "#2a2a2e80",
  },
};

/** A theme with Settings > Colors' overrides on the colors the editor shares with App.css. */
function withColors(theme: Theme, c: Colors[Scheme]): Theme {
  const text = c.text;
  // Plain text tokens are drawn in the editor's text color, so they follow a custom one.
  const plain = theme.colors["editor.foreground"].slice(1);
  return {
    ...theme,
    rules: text
      ? theme.rules.map((r) =>
          r.foreground === plain ? { ...r, foreground: text.slice(1) } : r,
        )
      : theme.rules,
    colors: {
      ...theme.colors,
      ...(c.bg && { "editor.background": c.bg }),
      ...(text && {
        "editor.foreground": text,
        "editorLineNumber.activeForeground": text,
        "editorCursor.foreground": text,
      }),
      ...(c.panel && { "editor.lineHighlightBackground": c.panel }),
    },
  };
}

function defineThemes() {
  const c = currentColors();
  monaco.editor.defineTheme("dbique-light", withColors(LIGHT, c.light));
  monaco.editor.defineTheme("dbique-dark", withColors(DARK, c.dark));
}
defineThemes();
// Redefining the active theme re-applies it, so open editors follow a change right away.
subscribeColors(defineThemes);

/** The Monaco theme for the app's color scheme. */
export const editorTheme = (dark: boolean) =>
  dark ? "dbique-dark" : "dbique-light";

/**
 * Text as editor-colored HTML (token spans, `<br/>` between lines), for read-only previews.
 * Sets the shared theme first: a dialog can open before any editor has.
 */
export async function colorize(
  text: string,
  language: string,
): Promise<string> {
  monaco.editor.setTheme(
    editorTheme(document.documentElement.dataset.theme === "dark"),
  );
  const html = await monaco.editor.colorize(text, language, { tabSize: 2 });
  // Monaco keeps spacing with non-breaking spaces, which stops long lines from wrapping at words;
  // the preview's `white-space: pre-wrap` keeps the spacing anyway.
  return html.replace(/&#160;|&nbsp;|\u00a0/g, " ");
}

// Query tabs the completion provider serves, by their model's URI. Other editors
// (value viewers, schema diffs) are not in it, so they get no suggestions.
const completionTargets = new Map<string, CompletionTarget>();

/** Tells the completion provider what a query tab's editor queries; `null` when the tab closes. */
export function setCompletionTarget(
  tabId: string,
  target: CompletionTarget | null,
) {
  const key = monaco.Uri.parse(tabId).toString();
  if (target) completionTargets.set(key, target);
  else completionTargets.delete(key);
}

export const LANGUAGE: Record<Kind, string> = {
  mysql: "mysql",
  // The mongo shell's syntax is JavaScript-like; JSON command documents highlight fine in it.
  mongodb: "javascript",
  redis: "plaintext",
};

// Per language, not "*": a language with a provider of its own (JSON) is asked first, and a
// provider of another group is not asked once that one answers.
registerCompletion(monaco, Object.values(LANGUAGE), (model) =>
  completionTargets.get(model.uri.toString()),
);

/** The editor's font family for the chosen app font; "" means the app's mono stack. */
export function editorFamily(family: string): string {
  // App.css `--font-mono-base`: Cascadia Mono first, Korean fonts before the generic `monospace`
  // (Windows draws Hangul in GulimChe otherwise). Read here, after the stylesheet is in; never
  // empty, so clearing the editor font restores it (updateOptions ignores undefined).
  const base = getComputedStyle(document.documentElement)
    .getPropertyValue("--font-mono-base")
    .trim();
  const list = familyList(family);
  return list ? `${list}, ${base}` : base;
}

/**
 * Replaces a query tab's editor text as one undoable edit. Each tab keeps its own model (the
 * editor's `path` is the tab id), so this works before the editor mounts and while the tab is hidden.
 */
export function setQueryText(tabId: string, kind: Kind, text: string) {
  const uri = monaco.Uri.parse(tabId);
  const model =
    monaco.editor.getModel(uri) ??
    monaco.editor.createModel("", LANGUAGE[kind], uri);
  model.pushStackElement();
  model.pushEditOperations(
    [],
    [{ range: model.getFullModelRange(), text }],
    () => null,
  );
  model.pushStackElement();
}

/**
 * Adds `text` to the end of a query tab, keeping what is there, as one undoable edit:
 * a blank line apart (MySQL also gets the `;` that ends the statement before it, since only `;`
 * splits there). Never over a selection, so inserting several answers in a row keeps them all.
 * The cursor ends on the inserted text, so Ctrl+Enter runs exactly that statement.
 */
export function insertQueryText(tabId: string, kind: Kind, text: string) {
  const uri = monaco.Uri.parse(tabId);
  const model =
    monaco.editor.getModel(uri) ??
    monaco.editor.createModel("", LANGUAGE[kind], uri);
  const end = model.getFullModelRange().getEndPosition();
  const body = model.getValue().trimEnd();
  const lead =
    body === ""
      ? ""
      : `${kind === "mysql" && !body.endsWith(";") ? ";" : ""}\n\n`;
  // From the end of the last text, so trailing blank lines collapse to the one separator.
  const start = body.length;
  model.pushStackElement();
  model.pushEditOperations(
    [],
    [
      {
        range: monaco.Range.fromPositions(model.getPositionAt(start), end),
        text: lead + text,
      },
    ],
    () => null,
  );
  model.pushStackElement();
  // Only the shown tab has an editor on its model. The inserted text runs to the model's end.
  const editor = monaco.editor.getEditors().find((e) => e.getModel() === model);
  if (editor) {
    const at = model.getFullModelRange().getEndPosition();
    editor.setPosition(at);
    editor.revealPositionInCenterIfOutsideViewport(at);
  }
}

/** The text of a query tab's editor, "" while it has no model yet. */
export function getQueryText(tabId: string): string {
  return monaco.editor.getModel(monaco.Uri.parse(tabId))?.getValue() ?? "";
}
