import type { ReactNode } from "react";
import { useT } from "../lib/i18n";
import { editorAction, tip, useKeymap } from "../lib/keymap";
import type { EngineRunner } from "../lib/run";
import type { Kind } from "../lib/types";
import { Icon, IconButton } from "./Icon";

/**
 * The editor header's run controls: Run all, Explain, Analyze (MariaDB) and the Continue on errors
 * toggle as icons, then `children` (the History toggle), then the one primary button: Run (the statement under
 * the caret or the selection). While something runs and the engine can stop it, Run is a red
 * Stop button of the same width.
 */
export function RunButton({
  kind,
  runner,
  running,
  continueOnError,
  onRun,
  onRunAll,
  onExplain,
  onAnalyze,
  onStop,
  onToggleContinue,
  children,
}: {
  kind: Kind;
  runner: EngineRunner;
  running: boolean;
  continueOnError: boolean;
  onRun: () => void;
  onRunAll: () => void;
  onExplain: () => void;
  onAnalyze: () => void;
  onStop: () => void;
  onToggleContinue: () => void;
  children?: ReactNode;
}) {
  const t = useT();
  useKeymap();
  return (
    <>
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
          {runner.analyze && (
            <IconButton
              icon="analyze"
              label={t("run.analyze")}
              disabled={running}
              onClick={onAnalyze}
            />
          )}
          <IconButton
            icon="skipErrors"
            label={t("run.continueOnError")}
            pressed={continueOnError}
            disabled={running}
            onClick={onToggleContinue}
          />
        </>
      )}
      {children}
      <span className="bar-sep" />
      {running && runner.cancel ? (
        <button
          type="button"
          className="btn danger"
          title={tip(t("run.stopTip"), editorAction(kind, "stop"))}
          onClick={onStop}
        >
          <Icon name="stop" />
          <span className="run-label">{t("run.stop")}</span>
        </button>
      ) : (
        <button
          type="button"
          className="btn primary"
          title={tip(t("run.runTip"), editorAction(kind, "run"))}
          disabled={running}
          onClick={onRun}
        >
          <Icon name="play" />
          <span className="run-label">{t("run.run")}</span>
        </button>
      )}
    </>
  );
}
