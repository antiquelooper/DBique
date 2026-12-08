// Command history of the Redis CLI for ↑/↓ and Ctrl+R: the connection's query
// history from the backend, which skips secrets and honours "record history",
// plus this session's commands, newest last.

export const HISTORY_MAX = 500;

/**
 * Does the command send or set a password? Such commands are kept nowhere, not even in this
 * session's list. Mirrors the Redis part of `carries_secret` in src-tauri/src/history.rs.
 */
export function carriesSecret(line: string): boolean {
  const lower = line.toLowerCase();
  const first = lower.split(/\s+/, 1)[0];
  return (
    first === "auth" ||
    ["requirepass", "masterauth", "acl setuser"].some((m) =>
      lower.includes(m),
    ) ||
    ((first === "hello" || first === "migrate") &&
      (lower.includes(" auth ") || lower.includes(" auth2 ")))
  );
}

/** `list` with `line` added as the newest; blank lines, secrets and a repeat of the newest are skipped. */
export function remember(list: readonly string[], line: string): string[] {
  const text = line.trim();
  if (!text || carriesSecret(text) || list[list.length - 1] === text) {
    return [...list];
  }
  return [...list, text].slice(-HISTORY_MAX);
}

/** Where ↑/↓ stands: `at` is the history index shown, `draft` the text typed before browsing. */
export interface Browse {
  at: number;
  draft: string;
}

/** ↑: the next older command. `null`: nothing older. */
export function older(
  list: readonly string[],
  browse: Browse | null,
  current: string,
): { browse: Browse; text: string } | null {
  const from = browse ? browse.at : list.length;
  if (from === 0) return null;
  const at = from - 1;
  return {
    browse: { at, draft: browse ? browse.draft : current },
    text: list[at],
  };
}

/** ↓: the next newer command, and past the newest the text that was being typed. */
export function newer(
  list: readonly string[],
  browse: Browse | null,
): { browse: Browse | null; text: string } | null {
  if (!browse) return null;
  if (browse.at + 1 >= list.length) return { browse: null, text: browse.draft };
  const at = browse.at + 1;
  return { browse: { ...browse, at }, text: list[at] };
}

/**
 * Ctrl+R: the index of the newest command before `before` that contains `query` (ignoring case),
 * or -1. Call again with the found index for the next older match.
 */
export function search(
  list: readonly string[],
  query: string,
  before: number,
): number {
  const needle = query.toLowerCase();
  if (!needle) return -1;
  for (let i = Math.min(before, list.length) - 1; i >= 0; i--) {
    if (list[i].toLowerCase().includes(needle)) return i;
  }
  return -1;
}
