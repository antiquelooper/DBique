import { useSyncExternalStore } from "react";
import type { AppError, QueryResult } from "../types";

// What a Redis query tab's CLI keeps outside its component, so other parts of the app can reach
// it: the line being typed (the editor text of other engines: restored with the tab, set by
// `putQuery`), and what the app asks the CLI to do (run a command, show an outside result).

export type Request =
  /** Run `text` (one or several lines) as if it was typed. */
  | { kind: "run"; text: string }
  /** Show what an outside run made (an AI Run card): `text` ran in `db`. */
  | {
      kind: "show";
      text: string;
      db: string;
      result?: QueryResult;
      error?: AppError;
    };

export interface CliTab {
  input: string;
  /** Bumped when the app puts text in the input: the CLI takes the focus. */
  focus: number;
  requests: Request[];
}

const NONE: CliTab = { input: "", focus: 0, requests: [] };
const tabs = new Map<string, CliTab>();
const listeners = new Set<() => void>();

const get = (id: string) => tabs.get(id) ?? NONE;
const set = (id: string, tab: CliTab) => {
  tabs.set(id, tab);
  for (const l of listeners) l();
};

export const cliInput = (id: string) => get(id).input;

/** The line being typed; `focus`: the CLI should take the keyboard (text put there by the app). */
export function setCliInput(id: string, input: string, focus = false) {
  const tab = get(id);
  set(id, { ...tab, input, focus: tab.focus + (focus ? 1 : 0) });
}

export function requestCli(id: string, request: Request) {
  const tab = get(id);
  set(id, { ...tab, requests: [...tab.requests, request] });
}

/** Takes the pending requests. */
export function takeRequests(id: string): Request[] {
  const tab = get(id);
  if (tab.requests.length === 0) return [];
  set(id, { ...tab, requests: [] });
  return tab.requests;
}

/** A closed tab's state is not kept. */
export function forgetCli(id: string) {
  tabs.delete(id);
}

const subscribe = (notify: () => void) => {
  listeners.add(notify);
  return () => {
    listeners.delete(notify);
  };
};

export const useCliTab = (id: string): CliTab =>
  useSyncExternalStore(subscribe, () => get(id));
