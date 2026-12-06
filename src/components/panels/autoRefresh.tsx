import { useState } from "react";
import { useT } from "../../lib/i18n";
import "./autoRefresh.css";

/**
 * Auto refresh of the monitoring panels. One control for MySQL, MongoDB and Redis
 * so the choices stay the same everywhere: 10 s at the shortest, so a panel never hammers a
 * server. Polling itself stays in each panel's hook, which already stops while its tab is hidden.
 */
export const REFRESH_SECONDS = [10, 30, 60];

export interface AutoRefresh {
  on: boolean;
  setOn: (on: boolean) => void;
  secs: number;
  setSecs: (secs: number) => void;
  /** The interval for a poll hook; null while off. */
  ms: number | null;
}

/** `defaultOn`: Server status panels start polling at 10 s, the others wait to be switched on. */
export function useAutoRefresh(defaultOn: boolean): AutoRefresh {
  const [on, setOn] = useState(defaultOn);
  const [secs, setSecs] = useState(REFRESH_SECONDS[0]);
  return { on, setOn, secs, setSecs, ms: on ? secs * 1000 : null };
}

export function AutoRefreshControl({ auto }: { auto: AutoRefresh }) {
  const t = useT();
  return (
    <span className="rf-auto">
      <label>
        <input
          type="checkbox"
          checked={auto.on}
          onChange={(e) => auto.setOn(e.target.checked)}
        />
        {t("refresh.auto")}
      </label>
      <select
        aria-label={t("refresh.interval")}
        value={auto.secs}
        disabled={!auto.on}
        onChange={(e) => auto.setSecs(Number(e.target.value))}
      >
        {REFRESH_SECONDS.map((s) => (
          <option key={s} value={s}>
            {s < 60
              ? t("refresh.seconds", { n: s })
              : t("refresh.minutes", { n: s / 60 })}
          </option>
        ))}
      </select>
    </span>
  );
}
