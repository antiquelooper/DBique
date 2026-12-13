/**
 * The table column a CSV header name stands for: the exact spelling first, else the one column
 * that differs only in case. PostgreSQL keeps `"ID"` and `id` apart, so two such columns match
 * nothing but their own spelling; MySQL names never collide that way.
 */
export function matchColumn(
  columns: string[],
  header: string | null,
): string | undefined {
  if (header === null) return undefined;
  if (columns.includes(header)) return header;
  const lower = header.toLowerCase();
  const folded = columns.filter((c) => c.toLowerCase() === lower);
  return folded.length === 1 ? folded[0] : undefined;
}
