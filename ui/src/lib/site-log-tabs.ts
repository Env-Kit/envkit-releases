import { NODE_FRAMEWORKS } from './framework';

/** Map a log-source kind to one of the site Logs sub-tab categories. */
export function logCategoryOf(kind: string): string | null {
  switch (kind) {
    case 'laravel':
    case 'app':
      return 'appLogs';
    case 'php':
      return 'phpFpm';
    case 'site':
      return 'server';
    case 'queue':
      return 'queue';
    case 'scheduler':
      return 'schedule';
    case 'dev':
      return 'vite';
    case 'custom':
      return 'custom';
    default:
      return null;
  }
}

/** Stable display order for the sub-tab strip. */
const CAT_ORDER = ['appLogs', 'custom', 'phpFpm', 'queue', 'schedule', 'vite', 'server', 'combined'];

/**
 * Whether a site is served through PHP. Node frameworks are a reverse-proxied
 * dev server and a proxy site forwards to a port EnvKit doesn't run, so
 * neither writes a php_error.log. Unknown (detail not loaded) counts as PHP so
 * the strip never drops a tab it might need.
 */
export function siteRunsPhp(framework: string | undefined): boolean {
  if (!framework) return true;
  return !NODE_FRAMEWORKS.has(framework) && framework !== 'proxy';
}

/**
 * The sub-tabs to show, in display order: one per category present in the
 * site's sources (no PHP-FPM tab for a site that doesn't run PHP), plus
 * Combined when there are at least two files to merge.
 */
export function siteLogCategories(
  kinds: readonly string[],
  opts: { framework?: string; combinable: boolean },
): string[] {
  const present = new Set<string>();
  for (const kind of kinds) {
    const c = logCategoryOf(kind);
    if (c) present.add(c);
  }
  if (!siteRunsPhp(opts.framework)) present.delete('phpFpm');
  if (opts.combinable) present.add('combined');
  return CAT_ORDER.filter((c) => present.has(c));
}

/** Keep the open tab while it is still shown; otherwise the first one. */
export function pickLogCategory(cats: readonly string[], current: string): string {
  if (cats.includes(current)) return current;
  return cats[0] ?? '';
}

/**
 * The source a category opens on: the open one while it is still listed; else the
 * "newest file" source (Laravel's laravel.log, a custom glob), which is the app's
 * own log; else the most recently written file. Sources come sorted by id, so in a
 * Laravel site storage/logs/browser.log (Laravel Boost) would otherwise win (#260).
 */
export function pickLogSource(
  sources: readonly { id: string; logical?: boolean; mtime?: number | null }[],
  current: string,
): string {
  if (sources.some((s) => s.id === current)) return current;
  const logical = sources.find((s) => s.logical);
  if (logical) return logical.id;
  let best = sources[0];
  for (const s of sources) if ((s.mtime ?? -1) > (best?.mtime ?? -1)) best = s;
  return best?.id ?? '';
}
