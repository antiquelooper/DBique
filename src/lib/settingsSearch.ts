/** The words of a Settings search, lower-cased; none means no text filter. */
export const queryWords = (query: string): string[] =>
  query.toLowerCase().split(/\s+/).filter(Boolean);

/** Whether every word appears somewhere in `texts`, ignoring case. */
export function matchesAll(
  words: readonly string[],
  texts: readonly (string | undefined)[],
): boolean {
  // A newline cannot be in a word, so no word matches across two texts.
  const hay = texts.join("\n").toLowerCase();
  return words.every((w) => hay.includes(w));
}

/**
 * Any of the words, case-insensitive, in one capture group: `text.split(re)` puts the hits at odd
 * indexes. Null when there are no words.
 */
export function wordsRegex(words: readonly string[]): RegExp | null {
  if (words.length === 0) return null;
  // Longest first, so a word inside a longer one does not cut that one's highlight short.
  const alternatives = [...words]
    .sort((a, b) => b.length - a.length)
    .map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  return new RegExp(`(${alternatives.join("|")})`, "giu");
}
