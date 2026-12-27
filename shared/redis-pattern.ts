/**
 * The Redis browser's search → SCAN MATCH pattern. Plain text becomes `*text*`
 * (glob characters escaped, so they match literally); text containing `*` is
 * used as-is. Shared so the search field's hint shows exactly what is sent.
 */
export function scanPattern(query: string): string {
  const q = query.trim();
  if (!q) return '*';
  if (q.includes('*')) return q;
  return `*${q.replace(/[?[\]\\]/g, (c) => `\\${c}`)}*`;
}
