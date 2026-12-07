import { useEffect, useState } from "react";
import { useT } from "../../lib/i18n";
import {
  ACTION_IDS,
  ACTIONS,
  type ActionId,
  bindingOf,
  type Chord,
  chordIssue,
  chordOf,
  conflicts,
  currentKeymap,
  DEFAULTS,
  formatChord,
  idsOf,
  isDefault,
  resetBindings,
  SCOPES,
  type Scope,
  scopeOf,
  setBindings,
  useKeymap,
} from "../../lib/keymap";
import { KIND_LABEL } from "../../lib/util";

/** A chord that collides with other actions, waiting for the user to say what to do. */
interface Clash {
  id: ActionId;
  chord: Chord;
  others: ActionId[];
}

/**
 * Settings > Keyboard: every action by scope, with its shortcut. Click a shortcut and
 * press the new keys; the change applies at once (the registry in `lib/keymap.ts` is what the
 * editor, the CLI and the window handlers read).
 */
export function KeymapSection() {
  const t = useT();
  useKeymap();
  const [scope, setScope] = useState<Scope>("common");
  const [recording, setRecording] = useState<ActionId | null>(null);
  // Why the last key was refused, for the row being recorded.
  const [refused, setRefused] = useState<{ id: ActionId; text: string } | null>(
    null,
  );
  const [clash, setClash] = useState<Clash | null>(null);

  const scopeName = (s: Scope) =>
    s === "common" ? t("keymap.scopeCommon") : KIND_LABEL[s];
  const actionName = (id: ActionId) =>
    `“${t(ACTIONS[id].label)}” (${scopeName(scopeOf(id))})`;

  /** Applies bindings and leaves the recording and its messages behind. */
  const apply = (changes: [ActionId, Chord | null][]) => {
    setBindings(changes);
    setRecording(null);
    setRefused(null);
    setClash(null);
  };

  const propose = (id: ActionId, chord: Chord) => {
    const keys = formatChord(chord);
    const issue = chordIssue(scopeOf(id), chord);
    if (issue) {
      // Stay in recording: the next key may be fine.
      setRefused({ id, text: t(`keymap.${issue}`, { keys }) });
      return;
    }
    const others = conflicts(id, chord, currentKeymap());
    if (others.length === 0) return apply([[id, chord]]);
    setRecording(null);
    setRefused(null);
    setClash({ id, chord, others });
  };

  // biome-ignore lint/correctness/useExhaustiveDependencies: the handler only needs the row being recorded; the rest is read fresh from the registry.
  useEffect(() => {
    if (!recording) return;
    const onKey = (e: KeyboardEvent) => {
      // The recorder owns the keyboard: Esc must not close Settings, F1 not open the manual.
      e.preventDefault();
      e.stopPropagation();
      if (["Control", "Shift", "Alt", "Meta"].includes(e.key)) return;
      const bare = !(e.ctrlKey || e.altKey || e.metaKey || e.shiftKey);
      const chord = chordOf(e);
      if (bare && e.key === "Escape") setRecording(null);
      else if (bare && e.key === "Backspace") apply([[recording, null]]);
      else if (chord) propose(recording, chord);
      else setRefused({ id: recording, text: t("keymap.unusable") });
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      // A Space that ended the recording would click the button again as it is released.
      window.addEventListener("keyup", (e) => e.preventDefault(), {
        capture: true,
        once: true,
      });
    };
  }, [recording]);

  const keyOf = (id: ActionId) => {
    const chord = bindingOf(id);
    return chord ? formatChord(chord) : "";
  };
  const ids = idsOf(scope);
  const hint =
    scope === "common"
      ? t("keymap.hintCommon")
      : scope === "redis"
        ? t("keymap.hintRedis")
        : t("keymap.hintEngine", { engine: KIND_LABEL[scope] });

  const clashText = (c: Clash) => {
    const keys = formatChord(c.chord);
    const others = c.others.map(actionName).join(", ");
    if (c.others.some((o) => scopeOf(o) === scopeOf(c.id))) {
      return t("keymap.conflictSame", { keys, others });
    }
    // The engine side wins in that engine's tabs, whichever of the two is the engine.
    const engines = [c.id, ...c.others]
      .map(scopeOf)
      .filter((s) => s !== "common")
      .map(scopeName);
    return t("keymap.conflictOver", {
      keys,
      others,
      engine: [...new Set(engines)].join(" / "),
    });
  };

  return (
    <div className="settings-form">
      <p className="modal-text muted small">{t("keymap.hint")}</p>
      <fieldset
        className="segmented keymap-scopes"
        aria-label={t("keymap.scope")}
      >
        {SCOPES.map((s) => (
          <button
            key={s}
            type="button"
            aria-pressed={scope === s}
            onClick={() => {
              setScope(s);
              setRecording(null);
              setRefused(null);
              setClash(null);
            }}
          >
            {scopeName(s)}
          </button>
        ))}
      </fieldset>
      <p className="modal-text muted small">{hint}</p>

      <ul className="keymap-list">
        {ids.map((id) => {
          const keys = keyOf(id);
          const mine = clash?.id === id ? clash : null;
          return (
            <li key={id} className="keymap-row">
              <span className="keymap-name">{t(ACTIONS[id].label)}</span>
              <button
                type="button"
                className="btn compact keymap-keys"
                aria-pressed={recording === id}
                title={t("keymap.change")}
                onClick={() => {
                  setClash(null);
                  setRefused(null);
                  setRecording(id);
                }}
                onBlur={() => setRecording((r) => (r === id ? null : r))}
              >
                {recording === id ? (
                  t("keymap.press")
                ) : keys ? (
                  <kbd>{keys}</kbd>
                ) : (
                  <span className="muted">{t("keymap.unassigned")}</span>
                )}
              </button>
              <button
                type="button"
                className="btn compact"
                disabled={isDefault(id)}
                title={t("keymap.resetTip", {
                  keys: formatChord(DEFAULTS[id]),
                })}
                onClick={() => apply([[id, DEFAULTS[id]]])}
              >
                {t("keymap.reset")}
              </button>
              {refused?.id === id && (
                <p className="keymap-note danger" role="alert">
                  {refused.text}
                </p>
              )}
              {mine && (
                <div className="keymap-note warn" role="alert">
                  <span>{clashText(mine)}</span>
                  {mine.others.length === 1 && (
                    <button
                      type="button"
                      className="btn compact"
                      title={t("keymap.swapTip", {
                        other: actionName(mine.others[0]),
                        keys: keys || t("keymap.unassigned"),
                      })}
                      onClick={() =>
                        apply([
                          [id, mine.chord],
                          [mine.others[0], bindingOf(id)],
                        ])
                      }
                    >
                      {t("keymap.swap")}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn compact"
                    onClick={() =>
                      apply([
                        [id, mine.chord],
                        ...mine.others.map((o): [ActionId, null] => [o, null]),
                      ])
                    }
                  >
                    {t("keymap.clearOther")}
                  </button>
                  {mine.others.every((o) => scopeOf(o) !== scopeOf(id)) && (
                    <button
                      type="button"
                      className="btn compact"
                      onClick={() => apply([[id, mine.chord]])}
                    >
                      {t("keymap.keepBoth")}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn compact"
                    onClick={() => setClash(null)}
                  >
                    {t("keymap.cancel")}
                  </button>
                </div>
              )}
            </li>
          );
        })}
      </ul>

      <div className="settings-actions">
        <button
          type="button"
          className="btn"
          disabled={ids.every(isDefault)}
          onClick={() => {
            resetBindings(ids);
            setClash(null);
          }}
        >
          {t("keymap.resetScope", { scope: scopeName(scope) })}
        </button>
        <button
          type="button"
          className="btn"
          disabled={ACTION_IDS.every(isDefault)}
          onClick={() => {
            resetBindings(ACTION_IDS);
            setClash(null);
          }}
        >
          {t("keymap.resetAll")}
        </button>
      </div>
    </div>
  );
}
