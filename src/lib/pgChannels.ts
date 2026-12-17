/** Channel names from a comma-separated list. A double-quoted name is one channel even with a
 * comma in it, and `""` inside it is a literal quote; an unterminated quote runs to the end.
 * Unquoted names are trimmed; empty names are dropped. */
export function parseChannels(text: string): string[] {
  const names: string[] = [];
  let name = "";
  let quoted = false;
  let i = 0;
  const flush = () => {
    const n = quoted ? name : name.trim();
    if (n) names.push(n);
    name = "";
    quoted = false;
  };
  while (i < text.length) {
    const c = text[i++];
    if (c === ",") flush();
    else if (c === '"' && !name.trim()) {
      quoted = true;
      name = "";
      while (i < text.length) {
        const q = text[i++];
        if (q !== '"') name += q;
        else if (text[i] === '"') name += text[i++];
        else break;
      }
      // Whatever follows the closing quote up to the next comma is dropped.
      while (i < text.length && text[i] !== ",") i++;
    } else name += c;
  }
  flush();
  return names;
}
