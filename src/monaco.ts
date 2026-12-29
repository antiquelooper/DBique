import { loader } from "@monaco-editor/react";
import * as monaco from "monaco-editor/editor";
import "monaco-editor/features/register.all";
import "monaco-editor/languages/definitions/javascript/register";
import "monaco-editor/languages/definitions/mysql/register";
import "monaco-editor/languages/definitions/pgsql/register";
import "monaco-editor/languages/definitions/sql/register";
import "monaco-editor/languages/features/json/register";
import EditorWorker from "monaco-editor/editor/editor.worker?worker";
import JsonWorker from "monaco-editor/language/json/json.worker?worker";
import {
  type CompletionTarget,
  registerCompletion,
} from "./lib/complete/provider";
import { familyList } from "./lib/fonts";
import { terminator } from "./lib/run";
import type { Kind } from "./lib/types";

// The CSP forbids the CDN that @monaco-editor/react loads from by default, so bundle Monaco and its workers.
self.MonacoEnvironment = {
  getWorker: (_id, label) =>
    label === "json" ? new JsonWorker() : new EditorWorker(),
};
loader.config({ monaco });

type Theme = monaco.editor.IStandaloneThemeData;

// The editor's colors follow App.css's neutral palette: the background is --code, text is --text,
// and the syntax uses one violet, amber, green and orange per theme (the same values as the
// MongoDB document view's --bson-* colors). Nothing here is blue: the base themes' blue
// selection, focus, list and find-toggle colors are overridden too. Red and green appear only
// in the diff colors, where they mean a deleted or an added line.
const LIGHT: Theme = {
  base: "vs",
  inherit: true,
  rules: [
    { token: "keyword", foreground: "7a3db8" },
    // Functions (COUNT, SUM, NOW) are the SQL languages' `predefined` tokens.
    { token: "predefined", foreground: "8a5a00" },
    { token: "string", foreground: "1e6b38" },
    { token: "number", foreground: "b23a0a" },
    { token: "comment", foreground: "8b8a86", fontStyle: "italic" },
    { token: "operator", foreground: "37352f" },
    { token: "identifier", foreground: "37352f" },
    { token: "type.identifier", foreground: "37352f" },
    // The base themes color SQL tokens by their full name (`string.sql` red, `predefined.sql`
    // magenta, `operator.sql` gray), which beats the rules above; NOT, NULL, AND read as keywords.
    { token: "string.sql", foreground: "1e6b38" },
    { token: "predefined.sql", foreground: "8a5a00" },
    { token: "operator.sql", foreground: "7a3db8" },
    // JSON in the value panel: the base theme makes keys red.
    { token: "string.key.json", foreground: "37352f" },
    { token: "string.value.json", foreground: "1e6b38" },
  ],
  colors: {
    "editor.background": "#f7f6f3",
    "editor.foreground": "#37352f",
    "editorLineNumber.foreground": "#a09e99",
    "editorLineNumber.activeForeground": "#37352f",
    "editor.lineHighlightBackground": "#37352f0a",
    "editor.selectionBackground": "#37352f33",
    "editor.inactiveSelectionBackground": "#37352f1f",
    "editor.selectionHighlightBackground": "#37352f14",
    "editor.wordHighlightBackground": "#37352f14",
    "editor.wordHighlightStrongBackground": "#37352f1f",
    "editor.findMatchBackground": "#f0b93c99",
    "editor.findMatchHighlightBackground": "#f0b93c4d",
    "editorBracketMatch.background": "#37352f14",
    "editorBracketMatch.border": "#37352f40",
    "editorCursor.foreground": "#37352f",
    // A soft green and red: a pale line tint, a deeper tint on the changed words.
    "diffEditor.insertedLineBackground": "#2e9e6b1c",
    "diffEditor.insertedTextBackground": "#2e9e6b40",
    "diffEditor.removedLineBackground": "#eb57571a",
    "diffEditor.removedTextBackground": "#eb575740",
    "diffEditorGutter.insertedLineBackground": "#2e9e6b33",
    "diffEditorGutter.removedLineBackground": "#eb575733",
    "diffEditor.diagonalFill": "#37352f14",
    // Nested brackets cycle through the syntax colors instead of the base theme's blue.
    "editorBracketHighlight.foreground1": "#7a3db8",
    "editorBracketHighlight.foreground2": "#8a5a00",
    "editorBracketHighlight.foreground3": "#b23a0a",
    // The widgets inside the editor (suggestions, hover, find, context menu): --raise with a
    // strong hairline, a neutral selection and focus ring.
    focusBorder: "#37352f8c",
    "editorWidget.background": "#ffffff",
    "editorWidget.border": "#37352f2b",
    "editorHoverWidget.background": "#ffffff",
    "editorHoverWidget.border": "#37352f2b",
    "editorSuggestWidget.background": "#ffffff",
    "editorSuggestWidget.border": "#37352f2b",
    "editorSuggestWidget.foreground": "#37352f",
    "editorSuggestWidget.selectedBackground": "#37352f14",
    "editorSuggestWidget.highlightForeground": "#1f1e1b",
    "editorSuggestWidget.focusHighlightForeground": "#1f1e1b",
    "list.hoverBackground": "#37352f0f",
    "list.activeSelectionBackground": "#37352f14",
    "list.activeSelectionForeground": "#1f1e1b",
    "list.inactiveSelectionBackground": "#37352f14",
    "list.focusBackground": "#37352f14",
    "list.highlightForeground": "#1f1e1b",
    "inputOption.activeBackground": "#37352f1f",
    "inputOption.activeBorder": "#37352f8c",
    "inputOption.activeForeground": "#1f1e1b",
    "editorLink.activeForeground": "#37352f",
    "menu.background": "#ffffff",
    "menu.foreground": "#37352f",
    "menu.selectionBackground": "#37352f14",
    "menu.selectionForeground": "#1f1e1b",
    "menu.separatorBackground": "#37352f17",
  },
};
const DARK: Theme = {
  base: "vs-dark",
  inherit: true,
  rules: [
    { token: "keyword", foreground: "c9a0f0" },
    { token: "predefined", foreground: "e2bc72" },
    { token: "string", foreground: "93ce9f" },
    { token: "number", foreground: "f2a97c" },
    { token: "comment", foreground: "7c7c7c", fontStyle: "italic" },
    { token: "operator", foreground: "d4d4d4" },
    { token: "identifier", foreground: "d4d4d4" },
    { token: "type.identifier", foreground: "d4d4d4" },
    { token: "string.sql", foreground: "93ce9f" },
    { token: "predefined.sql", foreground: "e2bc72" },
    { token: "operator.sql", foreground: "c9a0f0" },
    { token: "string.key.json", foreground: "d4d4d4" },
    { token: "string.value.json", foreground: "93ce9f" },
  ],
  colors: {
    "editor.background": "#1e1e1e",
    "editor.foreground": "#d4d4d4",
    "editorLineNumber.foreground": "#707070",
    "editorLineNumber.activeForeground": "#d4d4d4",
    "editor.lineHighlightBackground": "#ffffff0a",
    "editor.selectionBackground": "#ffffff38",
    "editor.inactiveSelectionBackground": "#ffffff1f",
    "editor.selectionHighlightBackground": "#ffffff14",
    "editor.wordHighlightBackground": "#ffffff14",
    "editor.wordHighlightStrongBackground": "#ffffff1f",
    "editor.findMatchBackground": "#e5b84c73",
    "editor.findMatchHighlightBackground": "#e5b84c38",
    "editorBracketMatch.background": "#ffffff14",
    "editorBracketMatch.border": "#ffffff40",
    "editorCursor.foreground": "#d4d4d4",
    "diffEditor.insertedLineBackground": "#4db78322",
    "diffEditor.insertedTextBackground": "#4db78355",
    "diffEditor.removedLineBackground": "#eb575722",
    "diffEditor.removedTextBackground": "#eb575755",
    "diffEditorGutter.insertedLineBackground": "#4db78340",
    "diffEditorGutter.removedLineBackground": "#eb575740",
    "diffEditor.diagonalFill": "#ffffff12",
    "editorBracketHighlight.foreground1": "#c9a0f0",
    "editorBracketHighlight.foreground2": "#e2bc72",
    "editorBracketHighlight.foreground3": "#f2a97c",
    focusBorder: "#ffffff8c",
    "editorWidget.background": "#272727",
    "editorWidget.border": "#ffffff21",
    "editorHoverWidget.background": "#272727",
    "editorHoverWidget.border": "#ffffff21",
    "editorSuggestWidget.background": "#272727",
    "editorSuggestWidget.border": "#ffffff21",
    "editorSuggestWidget.foreground": "#d4d4d4",
    "editorSuggestWidget.selectedBackground": "#ffffff17",
    "editorSuggestWidget.highlightForeground": "#ededed",
    "editorSuggestWidget.focusHighlightForeground": "#ededed",
    "list.hoverBackground": "#ffffff0e",
    "list.activeSelectionBackground": "#ffffff17",
    "list.activeSelectionForeground": "#ededed",
    "list.inactiveSelectionBackground": "#ffffff17",
    "list.focusBackground": "#ffffff17",
    "list.highlightForeground": "#ededed",
    "inputOption.activeBackground": "#ffffff1f",
    "inputOption.activeBorder": "#ffffff8c",
    "inputOption.activeForeground": "#ededed",
    "editorLink.activeForeground": "#d4d4d4",
    "menu.background": "#272727",
    "menu.foreground": "#d4d4d4",
    "menu.selectionBackground": "#ffffff17",
    "menu.selectionForeground": "#ededed",
    "menu.separatorBackground": "#ffffff12",
  },
};

monaco.editor.defineTheme("dbique-light", LIGHT);
monaco.editor.defineTheme("dbique-dark", DARK);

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
  mariadb: "mysql",
  postgres: "pgsql",
  sqlite: "sql",
  // The mongo shell's syntax is JavaScript-like; JSON command documents highlight fine in it.
  mongodb: "javascript",
  redis: "plaintext",
};

// Per language, not "*": a language with a provider of its own (JSON) is asked first, and a
// provider of another group is not asked once that one answers. Each once: two engines share one.
registerCompletion(monaco, [...new Set(Object.values(LANGUAGE))], (model) =>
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
 * a blank line apart (SQL also gets the `;` that ends the statement before it, since only `;`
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
  // SQL: the `;` that ends the last statement goes right after it, not after a comment that may follow.
  const term =
    kind === "mongodb" || kind === "redis" ? null : terminator(kind, body);
  // From the end of the last text, so trailing blank lines collapse to the one separator.
  const start = term?.at ?? body.length;
  const lead =
    (term ? term.text + body.slice(term.at) : "") + (body === "" ? "" : "\n\n");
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

/** Frees the text of a closed tab no editor ever opened on. */
export function dropQueryText(tabId: string) {
  monaco.editor.getModel(monaco.Uri.parse(tabId))?.dispose();
}

/** The text of a query tab's editor, "" while it has no model yet. */
export function getQueryText(tabId: string): string {
  return monaco.editor.getModel(monaco.Uri.parse(tabId))?.getValue() ?? "";
}
