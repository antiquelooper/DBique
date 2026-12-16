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
import { Icon } from "../Icon";
import { ErrorBox } from "../Modal";
import {
  type SectionProps,
  SettingGroup,
  SettingRow,
  useFilter,
} from "./SettingRow";

/** Settings > About: the version and its updates, project links, and help for bug reports. */
export function AboutSection({ update }: SectionProps) {
  const t = useT();
  const lang = useLang();
  const { active } = useFilter();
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
  const available = update.available ?? status?.available ?? null;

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
    <>
      {!active && (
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
      )}

      <SettingGroup label={t("about.updates")}>
        <SettingRow
          label={
            ready
              ? t("about.ready", { version: ready })
              : available
                ? t(
                    update.downloading
                      ? "about.downloading"
                      : "about.available",
                    {
                      version: available,
                    },
                  )
                : checking
                  ? t("about.checking")
                  : status?.checkedAt
                    ? t("about.upToDate")
                    : t("about.notChecked")
          }
          description={
            status?.checkedAt
              ? t("about.checkedAt", {
                  time: new Date(status.checkedAt).toLocaleString(locale()),
                })
              : t("about.autoCheck")
          }
          keywords={`${t("about.status")} ${t("about.check")}`}
        >
          {ready ? (
            <button
              type="button"
              className="btn primary"
              onClick={() => update.onInstall(ready)}
            >
              {t("about.restart")}
            </button>
          ) : available ? (
            <button
              type="button"
              className="btn primary"
              disabled={update.downloading}
              onClick={() => update.onDownload(available)}
            >
              {t("about.download")}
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
        </SettingRow>
      </SettingGroup>

      <SettingGroup label={t("about.links")}>
        <SettingRow label="GitHub" onClick={() => open("repo")}>
          <Icon name="chevron" />
        </SettingRow>
        <SettingRow
          label={t("about.releaseNotes")}
          onClick={() => open("releaseNotes")}
        >
          <Icon name="chevron" />
        </SettingRow>
        <SettingRow
          label={t("about.reportBug")}
          onClick={() => open("newIssue")}
        >
          <Icon name="chevron" />
        </SettingRow>
        <SettingRow
          label={t("about.manual")}
          onClick={() => open(lang === "ko" ? "manual" : "manualEn")}
        >
          <Icon name="chevron" />
        </SettingRow>
      </SettingGroup>

      <SettingGroup label={t("about.support")}>
        <SettingRow
          label={t("about.dataDir")}
          description={t("about.dataDirHint")}
          detail={<code className="about-path">{info?.dataDir}</code>}
        >
          <button
            type="button"
            className="btn"
            onClick={() =>
              api.openDataDir().catch((e) => setError(toAppError(e)))
            }
          >
            {t("about.openDataDir")}
          </button>
        </SettingRow>
        <SettingRow
          label={t("about.systemInfo")}
          description={t("about.systemInfoHint")}
        >
          <button
            type="button"
            className="btn"
            disabled={!info}
            onClick={() => copyInfo().catch((e) => setError(toAppError(e)))}
          >
            {copied ? t("common.copied") : t("about.copySystemInfo")}
          </button>
        </SettingRow>
      </SettingGroup>

      <SettingGroup label={t("about.license")}>
        <SettingRow label="MIT OR Apache-2.0" />
      </SettingGroup>

      {error && <ErrorBox error={error} />}
    </>
  );
}
