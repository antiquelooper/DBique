import { useEffect, useState } from "react";
import logo from "../../../src-tauri/icons/128x128.png";
import { api } from "../../lib/api";
import { locale, useLang, useT } from "../../lib/i18n";
import type {
  AboutLink,
  AppError,
  AppInfo,
  UpdateStatus,
} from "../../lib/types";
import { toAppError } from "../../lib/util";
import { providerLabel } from "../ai/AgentLogo";
import { ErrorBox } from "../Modal";

/** What Settings sections get from App: the release the app can restart into, if any. */
export interface SectionProps {
  update: { ready: string | null; onInstall: (version: string) => void };
}

/** Settings > About: the version and its updates, project links, and help for bug reports. */
export function AboutSection({ update }: SectionProps) {
  const t = useT();
  const lang = useLang();
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [status, setStatus] = useState<UpdateStatus | null>(null);
  const [checking, setChecking] = useState(false);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<AppError | null>(null);
  useEffect(() => {
    api.appInfo().then(setInfo);
    api.updateStatus().then(setStatus);
  }, []);
  const ready = update.ready ?? status?.ready ?? null;

  const check = async () => {
    setChecking(true);
    setError(null);
    try {
      setStatus(await api.updateCheck());
    } catch (e) {
      setError(toAppError(e));
    } finally {
      setChecking(false);
    }
  };
  const open = (link: AboutLink) =>
    api.openLink(link).catch((e) => setError(toAppError(e)));

  // For a bug report: versions only. Commands, URLs and keys stay out, as the text is pasted
  // into a public issue.
  const copyInfo = async () => {
    if (!info) return;
    const [ai, agent] = await Promise.all([
      api.getAiSettings(),
      api.aiAgentInfo(),
    ]);
    const aiLine =
      ai.provider === "acp"
        ? `${providerLabel(ai)} (ACP)${agent ? `, ${agent}` : ""}`
        : "OpenAI-compatible API";
    await navigator.clipboard.writeText(
      [
        `DBique ${info.version}`,
        `OS: ${info.os}`,
        `WebView: ${info.webview ?? "unknown"}`,
        `AI: ${aiLine}`,
      ].join("\n"),
    );
    setCopied(true);
  };
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(timer);
  }, [copied]);

  return (
    <div className="settings-form">
      <div className="about-head">
        <img src={logo} alt="" />
        <div>
          <div className="about-name">
            <strong>DBique</strong>
            {info && <span className="about-version">{info.version}</span>}
            {info?.version.startsWith("0.") && (
              <span className="chip">{t("about.beta")}</span>
            )}
          </div>
          <span className="muted">{t("about.tagline")}</span>
        </div>
      </div>

      <h2 className="settings-heading">{t("about.updates")}</h2>
      <div className="field">
        <span>{t("about.status")}</span>
        <div className="field-row">
          <span>
            {ready
              ? t("about.ready", { version: ready })
              : checking
                ? t("about.checking")
                : status?.checkedAt
                  ? t("about.upToDate")
                  : t("about.notChecked")}
          </span>
          <span className="spacer" />
          {ready ? (
            <button
              type="button"
              className="btn primary"
              onClick={() => update.onInstall(ready)}
            >
              {t("about.restart")}
            </button>
          ) : (
            <button
              type="button"
              className="btn"
              disabled={checking}
              onClick={check}
            >
              {t("about.check")}
            </button>
          )}
        </div>
      </div>
      <p className="hint">
        {status?.checkedAt
          ? t("about.checkedAt", {
              time: new Date(status.checkedAt).toLocaleString(locale()),
            })
          : t("about.autoCheck")}
      </p>

      <h2 className="settings-heading">{t("about.links")}</h2>
      <div className="settings-actions">
        <button type="button" className="btn" onClick={() => open("repo")}>
          GitHub
        </button>
        <button
          type="button"
          className="btn"
          onClick={() => open("releaseNotes")}
        >
          {t("about.releaseNotes")}
        </button>
        <button type="button" className="btn" onClick={() => open("newIssue")}>
          {t("about.reportBug")}
        </button>
        <button
          type="button"
          className="btn"
          onClick={() => open(lang === "ko" ? "manual" : "manualEn")}
        >
          {t("about.manual")}
        </button>
      </div>

      <h2 className="settings-heading">{t("about.support")}</h2>
      <div className="field">
        <span>{t("about.dataDir")}</span>
        <div className="field-row">
          <code className="about-path">{info?.dataDir}</code>
          <span className="spacer" />
          <button
            type="button"
            className="btn"
            onClick={() =>
              api.openDataDir().catch((e) => setError(toAppError(e)))
            }
          >
            {t("about.openDataDir")}
          </button>
        </div>
      </div>
      <p className="hint">{t("about.dataDirHint")}</p>
      <div className="field">
        <span>{t("about.systemInfo")}</span>
        <div className="field-row">
          <span className="spacer" />
          <button
            type="button"
            className="btn"
            disabled={!info}
            onClick={() => copyInfo().catch((e) => setError(toAppError(e)))}
          >
            {copied ? t("common.copied") : t("about.copySystemInfo")}
          </button>
        </div>
      </div>
      <p className="hint">{t("about.systemInfoHint")}</p>
      <div className="field">
        <span>{t("about.license")}</span>
        <span>MIT OR Apache-2.0</span>
      </div>

      {error && <ErrorBox error={error} />}
    </div>
  );
}
