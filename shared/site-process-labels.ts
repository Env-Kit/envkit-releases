/**
 * Default custom-process label suggestion, shared by the renderer and the
 * engine so both agree on what a new, unnamed process will be called.
 */

/** Next free "Process N" label, skipping any already present (case-insensitive). */
export function nextSiteProcessLabel(existing: string[]): string {
  const taken = new Set(existing.map((l) => l.trim().toLowerCase()).filter(Boolean));
  for (let n = 1; ; n++) {
    const candidate = `Process ${n}`;
    if (!taken.has(candidate.toLowerCase())) return candidate;
  }
}

/**
 * What a custom-process label may contain. Labels are display-only (the pid file,
 * log files and ids use the process id), so any language's letters and the usual
 * punctuation are fine — `Cabal (nanobot)` and `Nhắc tôi API & reminders` were
 * refused by the old ASCII-only rule. It must start with a letter
 * or digit; no control characters, quotes, `:` (the `process:<site>:<label>`
 * separator), `<`, `>`, `\` or `|`. Length is checked separately.
 */
export const PROCESS_LABEL_RE = /^[\p{L}\p{N}][\p{L}\p{M}\p{N} _.\-()[\]&+,#@!/']*$/u;
