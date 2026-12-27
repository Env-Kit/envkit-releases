import { noteReported } from './reported-errors';

/** The text of a rejected engine call, without Electron's IPC prefix. */
export function errorMessage(err: unknown): string {
  const raw = err instanceof Error ? err.message : String(err);
  // Electron prefixes rejected IPC errors with "Error invoking remote method '…': Error: ".
  const text = raw.replace(/^Error invoking remote method '[^']+': (?:Error: )?/, '');
  noteReported(err, text);
  return text;
}
