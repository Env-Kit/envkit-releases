/**
 * Which Site → Background sections can talk to Laravel's own tooling. The daemon only
 * runs Laravel dev, Octane, Reverb, queue workers and the scheduler for a site whose
 * framework is laravel AND whose app folder has `artisan` (`Site::is_laravel`), so a
 * site stored as Laravel without artisan (a failed create-project, a moved app folder,
 * Laravel picked by hand for another project) must not offer them: every read or click
 * was refused ("Laravel dev is only available for Laravel sites") and reported as an
 * error. Such a site still shows the Workers section, which says artisan is missing.
 */
export function laravelToolsAvailable(detail: { framework?: string | null; hasArtisan?: boolean | null }): boolean {
  return detail.framework === 'laravel' && detail.hasArtisan === true;
}
