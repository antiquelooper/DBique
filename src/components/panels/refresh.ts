import { createContext, useContext, useEffect, useRef } from "react";

/** Workspace gives each panel tab one, so its "Refresh" menu item can reach the panel's reload. */
export const PanelRefresh = createContext<
  ((reload: () => void) => () => void) | null
>(null);

/** Offers `reload` as the panel tab's refresh while mounted. Several loaders in one panel all run. */
export function useRegisterRefresh(reload: () => unknown) {
  const register = useContext(PanelRefresh);
  const latest = useRef(reload);
  useEffect(() => {
    latest.current = reload;
  });
  useEffect(() => register?.(() => void latest.current()), [register]);
}
