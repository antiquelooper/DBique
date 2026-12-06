import type { editor, IDisposable } from "monaco-editor/editor";
import type { EngineRunner } from "../lib/run";

/** Past this many characters the text is not rescanned on every pause: a dump file is not a script being edited. */
const MAX_TRACKED = 500_000;

/**
 * Softly highlights the statement Ctrl+Enter would run: the one under the caret, as the runner
 * cuts the text. A selection is what runs instead, so it clears the highlight.
 */
export function trackStatement(
  ed: editor.IStandaloneCodeEditor,
  runner: EngineRunner,
): IDisposable {
  const marks = ed.createDecorationsCollection();
  let timer: number | undefined;
  const refresh = () => {
    const model = ed.getModel();
    const sel = ed.getSelection();
    if (!model || !sel?.isEmpty() || model.getValueLength() > MAX_TRACKED) {
      marks.clear();
      return;
    }
    const text = model.getValue();
    const r = runner.statementAt(text, model.getOffsetAt(sel.getPosition()));
    if (!r) {
      marks.clear();
      return;
    }
    const from = model.getPositionAt(r.start);
    const to = model.getPositionAt(r.end);
    marks.set([
      {
        range: {
          startLineNumber: from.lineNumber,
          startColumn: from.column,
          endLineNumber: to.lineNumber,
          endColumn: to.column,
        },
        options: { className: "current-statement" },
      },
    ]);
  };
  // A burst of keystrokes or caret moves scans once.
  const soon = () => {
    window.clearTimeout(timer);
    timer = window.setTimeout(refresh, 120);
  };
  const listeners = [
    ed.onDidChangeCursorSelection(soon),
    ed.onDidChangeModelContent(soon),
  ];
  refresh();
  return {
    dispose: () => {
      window.clearTimeout(timer);
      for (const l of listeners) l.dispose();
      marks.clear();
    },
  };
}
