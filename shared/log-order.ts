/**
 * Every log list shows the newest entry first. Callers keep file order
 * (oldest first) internally and pass the result through here for display,
 * so a stack trace stays in its own order while the entries reverse.
 */

/** Chronological items (oldest first) → display order (newest first). */
export function newestFirst<T>(items: readonly T[]): T[] {
  const out = new Array<T>(items.length);
  for (let i = 0; i < items.length; i++) out[i] = items[items.length - 1 - i]!;
  return out;
}

/**
 * Lines of one log blob, newest line first. A trailing newline is the
 * terminator of the last line, not an extra blank entry.
 */
export function newestFirstText(text: string): string {
  if (!text) return text;
  const lines = text.split('\n');
  if (lines[lines.length - 1] === '') lines.pop();
  return newestFirst(lines).join('\n');
}
