/**
 * Which errors EnvKit's error telemetry really has. envkitd decides when an op fails
 * (error_report.rs `op_failed`: telemetry on, not an expected refusal, within the rate limit) and
 * marks its answer; the bridge puts the mark on the thrown error as `reported`. The texts the
 * window shows for such errors are kept here (bounded), because a toast is given only a text.
 */
const texts = new Set<string>();

/** True for an error envkitd marked as reported. */
export function errorWasReported(err: unknown): boolean {
  return err instanceof Error && (err as Error & { reported?: unknown }).reported === true;
}

/**
 * Remembers `text`, what the window shows for `err`, when `err` was reported; forgets it when not.
 * `err` may also be a text already made from one (`prettifyError(errorMessage(e))`).
 */
export function noteReported(err: unknown, text: string): void {
  if (typeof err === 'string' && !textWasReported(err)) return;
  texts.delete(text);
  if (typeof err !== 'string' && !errorWasReported(err)) return;
  texts.add(text);
  if (texts.size > 50) texts.delete(texts.values().next().value as string);
}

/** True when `text` (optionally behind a "Label: " prefix) is shown for a reported error. */
export function textWasReported(text: string): boolean {
  for (const t of texts) if (text === t || text.endsWith(`: ${t}`)) return true;
  return false;
}
