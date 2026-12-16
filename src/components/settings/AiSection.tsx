import { useEffect, useId, useState } from "react";
import { api } from "../../lib/api";
import { useT } from "../../lib/i18n";
import type { AcpAgent, AiSettings, AppError } from "../../lib/types";
import { toAppError } from "../../lib/util";
import { AGENTS, AgentLogo, withCode } from "../ai/AgentLogo";
import { Icon, IconButton } from "../Icon";
import { ErrorBox } from "../Modal";
import { AgentModels } from "./AgentModels";
import {
  type SectionProps,
  SettingGroup,
  SettingRow,
  useFilter,
} from "./SettingRow";

/** A preset agent, a custom ACP command, or the OpenAI-compatible HTTP API. */
type Choice = AcpAgent | "openai";

const CHOICES: Choice[] = [...AGENTS.map((a) => a.id), "custom", "openai"];

/** What the form sends; the rest of AiSettings is not edited here. */
const sameForm = (a: AiSettings, b: AiSettings) =>
  a.provider === b.provider &&
  a.acpAgent === b.acpAgent &&
  a.acpCommand === b.acpCommand &&
  a.baseUrl === b.baseUrl &&
  a.model === b.model;

/**
 * Settings > AI: the providers listed on the left, the picked one's details on the right. Edits
 * stay local until Save; leaving the section discards them.
 */
export function AiSection({ pick, onPick }: SectionProps) {
  const t = useT();
  const { active } = useFilter();
  const formId = useId();
  // As last saved, and as edited: only Base URL and Model are edited in place.
  const [saved, setSaved] = useState<AiSettings | null>(null);
  const [settings, setSettings] = useState<AiSettings | null>(null);
  const [choice, setChoice] = useState<Choice>("openai");
  // Kept apart from acpCommand so picking a preset and coming back restores it.
  const [custom, setCustom] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [clearKey, setClearKey] = useState(false);
  const [busy, setBusy] = useState<"test" | "save" | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    const init = (s: AiSettings) => {
      setSaved(s);
      setSettings(s);
      // A search result opens on the provider it showed.
      setChoice(
        CHOICES.find((c) => c === pick) ??
          (s.provider === "openai" ? "openai" : s.acpAgent),
      );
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
        sendResults: true,
      });
    });
  }, [pick]);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(timer);
  }, [copied]);

  const nameOf = (c: Choice) =>
    AGENTS.find((a) => a.id === c)?.name ??
    (c === "custom" ? t("ai.customAcp") : t("ai.openaiApi"));
  const inUse = (c: Choice) =>
    saved !== null &&
    (saved.provider === "openai" ? c === "openai" : c === saved.acpAgent);
  const keyNote = (c: Choice) =>
    c === "openai" && saved?.hasApiKey ? t("ai.keyStoredShort") : undefined;

  const sendResults = saved?.sendResults ?? true;
  // Saved at once, apart from the provider form and its Save.
  const setSendResults = (send: boolean) =>
    api.aiSetSendResults(send).then(
      () => {
        setSaved((s) => s && { ...s, sendResults: send });
        setSettings((s) => s && { ...s, sendResults: send });
      },
      (e) => setError(toAppError(e)),
    );
  const dataGroup = (
    <SettingGroup label={t("ai.dataGroup")}>
      <SettingRow
        label={t("ai.sendResults")}
        description={t("ai.sendResultsDesc")}
        keywords={t("ai.sendResultsKeywords")}
        modified={!sendResults}
        onReset={() => setSendResults(true)}
        note={
          sendResults ? (
            <p className="settings-warn" role="note">
              <Icon name="alertCircle" />
              <span>{t("ai.sendResultsOn")}</span>
            </p>
          ) : (
            <p className="settings-row-hint">{t("ai.sendResultsOff")}</p>
          )
        }
      >
        <input
          type="checkbox"
          className="switch"
          aria-label={t("ai.sendResults")}
          checked={sendResults}
          disabled={!saved}
          onChange={(e) => setSendResults(e.target.checked)}
        />
      </SettingRow>
    </SettingGroup>
  );

  if (active) {
    return (
      <>
        <SettingGroup label={t("ai.provider")}>
          {CHOICES.map((c) => (
            <SettingRow
              key={c}
              label={nameOf(c)}
              description={keyNote(c)}
              icon={<AgentLogo agent={c} />}
              onClick={() => onPick("ai", c)}
            >
              {inUse(c) && (
                <span className="provider-in-use">{t("ai.inUse")}</span>
              )}
              <Icon name="chevron" />
            </SettingRow>
          ))}
        </SettingGroup>
        {dataGroup}
      </>
    );
  }

  const preset = AGENTS.find((a) => a.id === choice);
  const openai = choice === "openai";
  // The fields of the provider not chosen are kept as they were.
  const payload = (s: AiSettings): AiSettings => ({
    ...s,
    provider: openai ? "openai" : "acp",
    acpAgent: openai ? s.acpAgent : choice,
    acpCommand:
      preset?.command ?? (choice === "custom" ? custom : s.acpCommand),
  });
  // Hidden key fields must not take effect while an agent is selected.
  const keyArg = openai ? (clearKey ? "" : apiKey || null) : null;
  const dirty =
    settings !== null &&
    saved !== null &&
    (keyArg !== null || !sameForm(payload(settings), saved));
  // The list belongs to the saved agent, the one `ai_models` starts.
  const savedAgent =
    saved?.provider === "acp" &&
    settings !== null &&
    !openai &&
    payload(settings).acpCommand === saved.acpCommand;

  const select = (c: Choice) => {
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
      let next = payload(settings);
      await api.saveAiSettings(next, keyArg);
      if (keyArg !== null) {
        // The key field is write-only: afterwards only the stored/not stored state remains.
        next = { ...next, hasApiKey: keyArg !== "" };
        setApiKey("");
        setClearKey(false);
      }
      setSettings(next);
      setSaved(next);
      setNotice(t("ai.saved"));
    } catch (e) {
      setError(toAppError(e));
    } finally {
      setBusy(null);
    }
  };

  const item = (c: Choice) => (
    <label key={c} className="provider">
      <input
        type="radio"
        name="ai-provider"
        className="sr-only"
        checked={c === choice}
        onChange={() => select(c)}
      />
      <AgentLogo agent={c} />
      <span className="provider-text">
        <span className="provider-name">{nameOf(c)}</span>
        {keyNote(c) && <span className="provider-sub">{keyNote(c)}</span>}
      </span>
      {inUse(c) && <span className="provider-in-use">{t("ai.inUse")}</span>}
    </label>
  );

  return (
    <>
      <p className="settings-lead">{t("ai.lead")}</p>
      <div className="providers">
        <div
          className="providers-list"
          role="radiogroup"
          aria-label={t("ai.provider")}
        >
          {AGENTS.map((a) => item(a.id))}
          <hr />
          {item("custom")}
          {item("openai")}
        </div>
        <div className="provider-detail">
          {settings ? (
            <div className="provider-body">
              <h2 className="provider-head">
                <AgentLogo agent={choice} />
                {nameOf(choice)}
              </h2>
              <form
                id={formId}
                className="provider-form"
                onSubmit={(e) => {
                  e.preventDefault();
                  save();
                }}
              >
                {preset && (
                  <>
                    <div className="field">
                      <span>{t("ai.command")}</span>
                      <div className="provider-command">
                        <code title={preset.command}>{preset.command}</code>
                        <IconButton
                          icon={copied ? "check" : "copy"}
                          label={
                            copied ? t("common.copied") : t("ai.copyCommand")
                          }
                          onClick={() =>
                            navigator.clipboard
                              .writeText(preset.command)
                              .then(() => setCopied(true))
                              .catch((e) => setError(toAppError(e)))
                          }
                        />
                      </div>
                    </div>
                    <div className="field">
                      <span>{t("ai.signIn")}</span>
                      <span>{withCode(t(preset.signIn))}</span>
                    </div>
                  </>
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
                          settings.hasApiKey
                            ? t("ai.keyKeep")
                            : t("ai.keyOptional")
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
                    <p className="provider-note">{t("ai.agentNote")}</p>
                    {/* Only Claude's built-in tools can be switched off (`disableBuiltInTools`). */}
                    {choice !== "claude" && (
                      <p className="provider-note warn">{t("ai.toolsNote")}</p>
                    )}
                  </>
                )}
              </form>
              {notice && (
                <div className="notice-box" role="status">
                  {notice}
                </div>
              )}
              {error && <ErrorBox error={error} />}
              {saved && savedAgent ? (
                <AgentModels key={saved.acpCommand} settings={saved} />
              ) : (
                !openai && (
                  <p className="provider-note">{t("ai.modelsAfterSave")}</p>
                )
              )}
            </div>
          ) : (
            <div className="provider-body">
              <p className="muted">{t("common.loading")}</p>
              {error && <ErrorBox error={error} />}
            </div>
          )}
          <footer className="provider-foot">
            {dirty && <span className="muted small">{t("ai.unsaved")}</span>}
            <span className="spacer" />
            <button
              type="button"
              className="btn"
              form={formId}
              title={t("ai.testTip")}
              disabled={busy !== null || !settings}
              onClick={(e) => test(e.currentTarget.form)}
            >
              {busy === "test" ? t("conn.testing") : t("conn.test")}
            </button>
            <button
              type="submit"
              className="btn primary"
              form={formId}
              disabled={busy !== null || !settings}
            >
              {busy === "save" ? t("common.saving") : t("common.save")}
            </button>
          </footer>
        </div>
      </div>
      {dataGroup}
    </>
  );
}
