/**
 * Site groups — a site carries an optional free-text `group` title and a
 * "group" is simply the set of sites sharing that title (no separate registry:
 * nothing to keep in sync, and a group disappears when its last site leaves).
 * This module is the ONE definition of what a valid title is; the engine
 * normalizes with it on write and the renderer validates with it before
 * calling, so both sides agree.
 */
export const SITE_GROUP_MAX_LENGTH = 40;

/**
 * Trim, collapse runs of inner whitespace, and return `null` for an empty
 * title (= "no group"). Throws when the trimmed title is longer than
 * `SITE_GROUP_MAX_LENGTH` so a typo'd paste can't produce a header that
 * wraps the whole page.
 */
export function normalizeSiteGroup(raw: unknown): string | null {
  if (raw === null || raw === undefined) return null;
  if (typeof raw !== 'string') throw new Error('Group name must be text.');
  const title = raw.replace(/\s+/g, ' ').trim();
  if (!title) return null;
  if (title.length > SITE_GROUP_MAX_LENGTH) {
    throw new Error(`Group name must be ${SITE_GROUP_MAX_LENGTH} characters or fewer.`);
  }
  return title;
}

/** True when `raw` would be accepted by `normalizeSiteGroup` as a real title. */
export function isValidSiteGroup(raw: string): boolean {
  try {
    return normalizeSiteGroup(raw) !== null;
  } catch {
    return false;
  }
}
