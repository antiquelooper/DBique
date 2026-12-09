import { useEffect, useState } from "react";
import { api } from "../../lib/api";
import { useT } from "../../lib/i18n";
import type { AcpAgent, AiSettings, AppError } from "../../lib/types";
import { toAppError } from "../../lib/util";
import { AGENTS, AgentLogo, withCode } from "../ai/AgentLogo";
import { Icon } from "../Icon";
import { ErrorBox } from "../Modal";
import { AgentModels } from "./AgentModels";

/** A preset agent, a custom ACP command, or the OpenAI-compatible HTTP API. */
type Choice = AcpAgent | "openai";

/** Settings > AI. Edits stay local until Save; leaving the screen discards them. */
export function AiSection() {
  const t = useT();
  const alternatives: [Choice, string][] = [
    ["custom", t("ai.customAcp")],
    ["openai", t("ai.openaiApi")],
  ];
  const [settings, setSettings] = useState<AiSettings | null>(null);
  const [choice, setChoice] = useState<Choice>("openai");
  // Kept apart from acpCommand so picking a preset and coming back restores it.
  const [custom, setCustom] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [clearKey, setClearKey] = useState(false);
  const [busy, setBusy] = useState<"test" | "save" | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<AppError | null>(null);

  useEffect(() => {
    const init = (s: AiSettings) => {
      setSettings(s);
      setChoice(s.provider === "openai" ? "openai" : s.acpAgent);
      if (s.acpAgent === "custom") setCustom(s.acpCommand);
    };
    api.getAiSettings().then(init, (e) => {
      setError(toAppError(e));
      // Still let the user enter fresh settings.
      init({
        provider: "openai",
        baseUrl: "",
        model: "",
        acpCommand: "",
        acpAgent: "custom",
        acpModel: "",
        hasApiKey: false,
      });
    });
  }, []);

  const preset = AGENTS.find((a) => a.id === choice);
  const openai = choice === "openai";
  // The fields of the provider not chosen are kept as they were.
  const payload = (s: AiSettings): AiSettings => ({
    ...s,
    provider: openai ? "openai" : "acp",
    acpAgent: choice === "openai" ? s.acpAgent : choice,
    acpCommand:
      preset?.command ?? (choice === "custom" ? custom : s.acpCommand),
  });
  // Hidden key fields must not take effect while an agent is selected.
  const keyArg = openai ? (clearKey ? "" : apiKey || null) : null;

  const pick = (c: Choice) => {
    setChoice(c);
    setNotice(null);
    setError(null);
  };

  const test = async (form: HTMLFormElement | null) => {
    if (!settings || !form?.reportValidity()) return;
    setBusy("test");
    setError(null);
    setNotice(null);
    try {
      setNotice(await api.aiTest(payload(settings), keyArg));
    } catch (e) {
      setError(toAppError(e));
    } finally {
      setBusy(null);
    }
  };

  const save = async () => {
    if (!settings) return;
    setBusy("save");
    setError(null);
    setNotice(null);
    try {
      const next = payload(settings);
      await api.saveAiSettings(next, keyArg);
      if (keyArg !== null) {
        // The key field is write-only: afterwards only the stored/not stored state remains.
        setSettings({ ...next, hasApiKey: keyArg !== "" });
        setApiKey("");
        setClearKey(false);
      } else {
        setSettings(next);
      }
      setNotice(t("ai.saved"));
    } catch (e) {
      setError(toAppError(e));
    } finally {
      setBusy(null);
    }
  };

  return (
    <>
      <form
        className="settings-form"
        onSubmit={(e) => {
          e.preventDefault();
          save();
        }}
      >
        {settings ? (
          <>
            <div
              className="providers"
              role="radiogroup"
              aria-label={t("ai.provider")}
            >
              {AGENTS.map((a) => (
                <ProviderOption
                  key={a.id}
                  id={a.id}
                  label={a.name}
                  choice={choice}
                  onPick={pick}
                />
              ))}
              <div className="providers-divider">{t("ai.or")}</div>
              {alternatives.map(([id, label]) => (
                <ProviderOption
                  key={id}
                  id={id}
                  label={label}
                  choice={choice}
                  onPick={pick}
                  compact
                />
              ))}
            </div>
            {preset && (
              <p className="provider-note">
                <code>{preset.command}</code>
                <br />
                {withCode(t(preset.signIn))}
              </p>
            )}
            {choice === "custom" && (
              <label className="field">
                <span>{t("ai.command")}</span>
                <input
                  type="text"
                  required
                  spellCheck={false}
                  value={custom}
                  placeholder="agent-command --acp"
                  onChange={(e) => setCustom(e.target.value)}
                />
              </label>
            )}
            {openai ? (
              <>
                <label className="field">
                  <span>{t("ai.baseUrl")}</span>
                  <input
                    type="url"
                    required
                    value={settings.baseUrl}
                    placeholder="https://api.openai.com/v1"
                    onChange={(e) =>
                      setSettings({ ...settings, baseUrl: e.target.value })
                    }
                  />
                </label>
                <label className="field">
                  <span>{t("ai.model")}</span>
                  <input
                    type="text"
                    required
                    value={settings.model}
                    placeholder="gpt-4o-mini"
                    onChange={(e) =>
                      setSettings({ ...settings, model: e.target.value })
                    }
                  />
                </label>
                <label className="field">
                  <span>{t("ai.apiKey")}</span>
                  <input
                    type="password"
                    autoComplete="off"
                    value={apiKey}
                    disabled={clearKey}
                    placeholder={
                      settings.hasApiKey ? t("ai.keyKeep") : t("ai.keyOptional")
                    }
                    onChange={(e) => setApiKey(e.target.value)}
                  />
                </label>
                <p className="hint">
                  {settings.hasApiKey ? t("ai.keyStored") : t("ai.keyNone")}
                </p>
                {settings.hasApiKey && (
                  <label className="check">
                    <input
                      type="checkbox"
                      checked={clearKey}
                      onChange={(e) => setClearKey(e.target.checked)}
                    />
                    {t("ai.keyRemove")}
                  </label>
                )}
              </>
            ) : (
              <>
                <p className="modal-text muted small">{t("ai.agentNote")}</p>
                {/* Only Claude's built-in tools can be switched off (`disableBuiltInTools`). */}
                {choice !== "claude" && (
                  <p className="modal-text muted small">{t("ai.toolsNote")}</p>
                )}
              </>
            )}
            {notice && (
              <div className="notice-box" role="status">
                {notice}
              </div>
            )}
          </>
        ) : (
          <p className="modal-text muted">{t("common.loading")}</p>
        )}
        {error && <ErrorBox error={error} />}
        <div className="settings-actions">
          <button
            type="button"
            className="btn"
            title={t("ai.testTip")}
            disabled={busy !== null || !settings}
            onClick={(e) => test(e.currentTarget.form)}
          >
            {busy === "test" ? t("conn.testing") : t("conn.test")}
          </button>
          <span className="spacer" />
          <button
            type="submit"
            className="btn primary"
            disabled={busy !== null || !settings}
          >
            {busy === "save" ? t("common.saving") : t("common.save")}
          </button>
        </div>
      </form>
      {/* The list belongs to the saved agent, the one `ai_models` starts. */}
      {settings?.provider === "acp" &&
        !openai &&
        payload(settings).acpCommand === settings.acpCommand && (
          <AgentModels key={settings.acpCommand} settings={settings} />
        )}
    </>
  );
}

function ProviderOption({
  id,
  label,
  choice,
  onPick,
  compact,
}: {
  id: Choice;
  label: string;
  choice: Choice;
  onPick: (choice: Choice) => void;
  compact?: boolean;
}) {
  const selected = id === choice;
  return (
    <label
      className={`provider${compact ? " compact" : ""}${selected ? " selected" : ""}`}
    >
      <input
        type="radio"
        name="ai-provider"
        className="sr-only"
        checked={selected}
        onChange={() => onPick(id)}
      />
      <AgentLogo agent={id} />
      <span className="provider-name">{label}</span>
      {selected && (
        <span className="provider-check">
          <Icon name="check" />
        </span>
      )}
    </label>
  );
}
