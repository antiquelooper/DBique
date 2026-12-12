/** Strings and numbers of JSON text, in order; a number is a token that does not start with a quote. */
const JSON_TOKENS = /"(?:[^"\\]|\\.)*"|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/g;
const numberTokens = (text: string) =>
  (text.match(JSON_TOKENS) ?? []).filter((s) => s[0] !== '"');

/** True when re-printing kept every number token: `JSON.stringify` rounds a big integer and drops `10.50`'s zero. */
export function keepsNumbers(original: string, pretty: string): boolean {
  const a = numberTokens(original);
  const b = numberTokens(pretty);
  return a.length === b.length && a.every((s, i) => s === b[i]);
}
