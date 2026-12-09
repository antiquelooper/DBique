import type { AcpModelChoice, AiSettings } from "./types";

const KEY = "dbique.hiddenModels";

type Model = AcpModelChoice["options"][number];

/**
 * Which agent a hidden list belongs to. A preset keeps its list when its pinned version (and so
 * its command) moves; a custom command is an agent of its own.
 */
export const agentKey = (s: Pick<AiSettings, "acpAgent" | "acpCommand">) =>
  s.acpAgent === "custom" ? `custom:${s.acpCommand}` : s.acpAgent;

function readAll(): Record<string, unknown> {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(KEY) ?? "null");
    return v && typeof v === "object" && !Array.isArray(v)
      ? (v as Record<string, unknown>)
      : {};
  } catch {
    return {};
  }
}

/** Only hidden models are stored, so a model an updated agent adds shows by default. */
export function hiddenModels(agent: string): Set<string> {
  const list = readAll()[agent];
  return new Set(
    Array.isArray(list)
      ? list.filter((v): v is string => typeof v === "string")
      : [],
  );
}

export function setHiddenModels(agent: string, hidden: ReadonlySet<string>) {
  const all = readAll();
  if (hidden.size > 0) all[agent] = [...hidden];
  else delete all[agent];
  localStorage.setItem(KEY, JSON.stringify(all));
}

/**
 * The AI panel's model menu: the current model first, hidden or not, then the models not hidden
 * in the agent's order. Agents may list one name for several values (OMP: an alias and its dated
 * version); each name shows once, the first one not hidden, which keeps menu labels unique.
 */
export function menuModels(
  choice: AcpModelChoice,
  current: string,
  hidden: ReadonlySet<string>,
): { picked: Model | undefined; rest: Model[] } {
  const picked = choice.options.find((o) => o.value === current);
  const names = new Set(picked ? [picked.name] : []);
  const rest = choice.options.filter(
    (o) => !hidden.has(o.value) && !names.has(o.name) && names.add(o.name),
  );
  return { picked, rest };
}
