/**
 * Site hostname rules shared by the engine (engine/sites.ts) and the renderer
 * (the onboarding host preview), so a preview never disagrees with the
 * hostname the engine actually serves.
 */

/** Clean a configured site TLD ("test" when empty or unusable). */
export function normalizeSiteTld(tld: string | null | undefined): string {
  const clean = (tld || '').trim().toLowerCase().replace(/^\.+/, '').replace(/[^a-z0-9.-]/g, '');
  return clean || 'test';
}

/**
 * DNS-safe label from a folder/site name: lowercased, spaces → hyphens, `_` and
 * other symbols dropped. Dropping symbols can leave an empty label
 * (`repo.hsi._.id` → `repo.hsi..id`) or a label that starts/ends with a hyphen,
 * which nginx refuses as a server name and then serves NO site at all — so each
 * dot-separated label is cleaned on its own and empty labels are removed.
 * A slug that was already a valid hostname comes out byte-identical (the
 * hostname is derived from the name on every load, never stored, so a change
 * here would rename existing sites). Nothing usable left → `site`, as before;
 * a second such site is refused by the registry's "already used" check.
 */
export function siteHostSlug(dirName: string): string {
  const slug = dirName
    .toLowerCase()
    .trim()
    .replace(/\s+/g, '-')
    .replace(/[^a-z0-9.-]/g, '')
    .split('.')
    .map((label) => label.replace(/-+/g, '-').replace(/^-+|-+$/g, ''))
    .filter(Boolean)
    .join('.');
  return slug || 'site';
}

/** `<slug>.<tld>` for a folder/site name. */
export function siteHostnameFor(dirName: string, tld: string): string {
  return `${siteHostSlug(dirName)}.${normalizeSiteTld(tld)}`;
}
