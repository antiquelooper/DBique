export interface ReplyPart {
  code: boolean;
  text: string;
  /** The AI asks DBique to run this block (```sql run db=name). */
  run?: boolean;
  /** Target database of a run; absent = the current one. */
  db?: string;
}

/**
 * Splits an answer into prose and fenced code blocks (```info on its own line); an unclosed
 * fence runs to the end. Everything renders as text, never as HTML.
 */
export function splitReply(text: string): ReplyPart[] {
  const parts: ReplyPart[] = [];
  let last = 0;
  for (const m of text.matchAll(/```([^\n`]*)\n([\s\S]*?)(?:```|$)/g)) {
    const prose = text.slice(last, m.index).trim();
    if (prose) parts.push({ code: false, text: prose });
    const code = m[2].replace(/\s+$/, "");
    const info = m[1].trim().split(/\s+/);
    const db = info.find((t) => t.startsWith("db="))?.slice(3);
    // An unclosed fence is an answer cut off mid-query (token limit): showing it is fine,
    // running it could run a DELETE whose WHERE never arrived.
    const run = info.includes("run") && m[0].endsWith("```");
    if (code) parts.push({ code: true, text: code, run, db });
    last = m.index + m[0].length;
  }
  const rest = text.slice(last).trim();
  if (rest) parts.push({ code: false, text: rest });
  return parts;
}
