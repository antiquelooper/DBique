import { useEffect, useState } from "react";
import { api } from "../../lib/api";
import { useT } from "../../lib/i18n";
import { agentKey, hiddenModels, setHiddenModels } from "../../lib/modelFilter";
import type { AcpModelChoice, AiSettings, AppError } from "../../lib/types";
import { toAppError } from "../../lib/util";
import { ErrorBox } from "../Modal";

/**
 * Settings > AI > Models: which of the saved agent's models the AI panel's menu lists. Applies at
 * once, apart from the form's Save. Mount it with `key={settings.acpCommand}`.
 */
export function AgentModels({ settings }: { settings: AiSettings }) {
  const t = useT();
  const agent = agentKey(settings);
  // undefined while loading; null when the agent offers no choice of model.
  const [models, setModels] = useState<AcpModelChoice | null | undefined>();
  const [error, setError] = useState<AppError | null>(null);
  const [hidden, setHidden] = useState(() => hiddenModels(agent));
  const [filter, setFilter] = useState("");

  useEffect(() => {
    api.aiModels().then(setModels, (e) => {
      setModels(null);
      setError(toAppError(e));
    });
  }, []);

  const save = (next: Set<string>) => {
    setHiddenModels(agent, next);
    setHidden(next);
  };

  const needle = filter.trim().toLowerCase();
  const shown =
    models?.options.filter(
      (o) =>
        o.name.toLowerCase().includes(needle) ||
        o.value.toLowerCase().includes(needle),
    ) ?? [];
  const allHidden = shown.length > 0 && shown.every((o) => hidden.has(o.value));
  const hiddenCount =
    models?.options.filter((o) => hidden.has(o.value)).length ?? 0;

  const toggle = (value: string, on: boolean) => {
    const next = new Set(hidden);
    if (on) next.delete(value);
    else next.add(value);
    save(next);
  };
  // Acts on the rows the filter shows, so "hide every Claude model" is a filter and one click.
  const toggleShown = () => {
    const next = new Set(hidden);
    for (const o of shown) {
      if (allHidden) next.delete(o.value);
      else next.add(o.value);
    }
    save(next);
  };

  return (
    <div className="settings-form">
      <h2 className="settings-heading">{t("ai.models")}</h2>
      <p className="modal-text muted small">{t("ai.modelsHint")}</p>
      {error ? (
        <ErrorBox error={error} />
      ) : models === undefined ? (
        <p className="modal-text muted">{t("ai.modelLoading")}</p>
      ) : models === null ? (
        <p className="modal-text muted">{t("ai.noModels")}</p>
      ) : (
        <>
          <div className="model-filter-bar">
            <input
              type="search"
              className="model-filter"
              spellCheck={false}
              value={filter}
              placeholder={t("ai.modelFilter")}
              aria-label={t("ai.modelFilter")}
              onChange={(e) => setFilter(e.target.value)}
            />
            <button
              type="button"
              className="btn compact"
              disabled={shown.length === 0}
              onClick={toggleShown}
            >
              {allHidden ? t("ai.modelsShowAll") : t("ai.modelsHideAll")}
            </button>
            <span className="muted small">
              {t("ai.modelsCount", {
                n: models.options.length,
                hidden: hiddenCount,
              })}
            </span>
          </div>
          <ul className="model-list">
            {shown.map((o) => (
              <li key={o.value}>
                <label
                  className={hidden.has(o.value) ? "muted" : undefined}
                  title={o.description || undefined}
                >
                  <input
                    type="checkbox"
                    checked={!hidden.has(o.value)}
                    onChange={(e) => toggle(o.value, e.target.checked)}
                  />
                  <span>{o.name}</span>
                  <code>{o.value}</code>
                </label>
              </li>
            ))}
          </ul>
        </>
      )}
    </div>
  );
}
