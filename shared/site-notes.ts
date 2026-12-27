/**
 * Per-site notes (#154): free text the user keeps about a project ("client X,
 * staging creds in 1Password", "needs PHP 7.4 until the upgrade"). Pure
 * metadata, like `group`: stored with the site record, never in envkit.json
 * (that file is committed and read back by apply), no vhost/hosts/SSL impact.
 * This module is the ONE definition of valid notes; the engine normalizes with
 * it on write and the renderer uses the same limit and preview.
 */
export const SITE_NOTES_MAX_LENGTH = 2000;

/**
 * CRLF/CR → LF, control characters other than tab/newline removed, trailing
 * spaces and surrounding blank lines trimmed. Empty → `null` (= no notes).
 * Throws above `SITE_NOTES_MAX_LENGTH` so a stray paste can't bloat sites.json.
 */
export function normalizeSiteNotes(raw: unknown): string | null {
  if (raw === null || raw === undefined) return null;
  if (typeof raw !== 'string') throw new Error('Notes must be text.');
  const text = raw
    .replace(/\r\n?/g, '\n')
    // eslint-disable-next-line no-control-regex
    .replace(/[\u0000-\u0008\u000b-\u001f\u007f]/g, '')
    .split('\n')
    .map((line) => line.replace(/[ \t]+$/, ''))
    .join('\n')
    .trim();
  if (!text) return null;
  if (text.length > SITE_NOTES_MAX_LENGTH) {
    throw new Error(`Notes must be ${SITE_NOTES_MAX_LENGTH} characters or fewer.`);
  }
  return text;
}

/** The first non-empty line, whitespace collapsed — the at-a-glance line on a site card. */
export function siteNotesPreview(notes: string | null | undefined): string {
  if (!notes) return '';
  const first = notes.split('\n').find((line) => line.trim()) ?? '';
  return first.replace(/\s+/g, ' ').trim();
}
