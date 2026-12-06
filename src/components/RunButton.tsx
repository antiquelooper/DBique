import { useT } from "../lib/i18n";
import { editorAction, tip, useKeymap } from "../lib/keymap";
import type { EngineRunner } from "../lib/run";
import type { Kind } from "../lib/types";
import { IconButton } from "./Icon";

/**
 * The editor bar's run controls: Run (the statement under the caret
 * or the selection), Run all, Explain and the Continue on errors toggle, one icon each. While
 * something runs and the engine can stop it, Run is a Stop button.
 */
export function RunButton({
  kind,
  runner,
  running,
  continueOnError,
  onRun,
  onRunAll,
  onExplain,
  onStop,
  onToggleContinue,
}: {
  kind: Kind;
  runner: EngineRunner;
  running: boolean;
  continueOnError: boolean;
  onRun: () => void;
  onRunAll: () => void;
  onExplain: () => void;
  onStop: () => void;
  onToggleContinue: () => void;
}) {
  const t = useT();
  useKeymap();
  return (
    <>
      {running && runner.cancel ? (
        <IconButton
          icon="stop"
          label={tip(t("run.stopTip"), editorAction(kind, "stop"))}
          onClick={onStop}
        />
      ) : (
        <IconButton
          icon="play"
          label={tip(t("run.runTip"), editorAction(kind, "run"))}
          disabled={running}
          onClick={onRun}
        />
      )}
      {runner.scripts && (
        <>
          <IconButton
            icon="playAll"
            label={tip(t("run.runAll"), editorAction(kind, "runAll"))}
            disabled={running}
            onClick={onRunAll}
          />
          {runner.explain && (
            <IconButton
              icon="explain"
              label={tip(t("run.explain"), editorAction(kind, "explain"))}
              disabled={running}
              onClick={onExplain}
            />
          )}
          <span className="bar-sep" />
          <IconButton
            icon="skipErrors"
            label={t("run.continueOnError")}
            pressed={continueOnError}
            disabled={running}
            onClick={onToggleContinue}
          />
        </>
      )}
    </>
  );
}
