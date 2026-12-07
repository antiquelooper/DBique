import type { Monaco } from "@monaco-editor/react";
import type { editor } from "monaco-editor/editor";
import { t } from "./i18n";
import {
  ACTIONS,
  type ActionId,
  bindingOf,
  monacoKeybinding,
  onKeymapChange,
} from "./keymap";
import type { Kind } from "./types";

// Common ones first: Monaco gives a chord to the action registered last, so an engine's own
// action wins over a Common one on the same keys, as it does everywhere else.
const COMMON: ActionId[] = [
  "common.history",
  "common.closeTab",
  "common.reopenTab",
];

const ENGINE = (kind: Kind): ActionId[] =>
  kind === "redis"
    ? []
    : [
        `${kind}.run`,
        `${kind}.runAll`,
        `${kind}.explain`,
        `${kind}.stop`,
        ...(kind === "mysql" ? (["mysql.format"] as const) : []),
      ];

/**
 * Gives a query editor the shortcuts the keymap says, and keeps them in step when the user
 * changes one: the old keys stop working, the new ones start, with no reload. Keys Monaco itself
 * uses (Ctrl+H replaces, Ctrl+Enter inserts a line) are taken over while the action is bound.
 */
export function bindEditorKeys(
  ed: editor.IStandaloneCodeEditor,
  monaco: Pick<Monaco, "KeyMod" | "KeyCode">,
  kind: Kind,
  run: (id: ActionId) => void,
) {
  const bound: { dispose(): void }[] = [];
  const release = () => {
    for (const action of bound.splice(0)) action.dispose();
  };
  const bind = () => {
    release();
    for (const id of [...COMMON, ...ENGINE(kind)]) {
      const chord = bindingOf(id);
      const keybinding = chord
        ? monacoKeybinding(chord, monaco.KeyMod, monaco.KeyCode)
        : null;
      bound.push(
        ed.addAction({
          id: `dbique.${id}`,
          label: t(ACTIONS[id].label),
          keybindings: keybinding === null ? [] : [keybinding],
          // Format is in the right-click menu, beside Monaco's Cut/Copy/Paste; the rest are on the editor bar.
          ...(id === "mysql.format" && {
            contextMenuGroupId: "1_modification",
          }),
          run: () => run(id),
        }),
      );
    }
  };
  bind();
  const unsubscribe = onKeymapChange(bind);
  ed.onDidDispose(() => {
    unsubscribe();
    release();
  });
}
