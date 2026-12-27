import type { PhpStackInfo } from '@shared/php-stack';
import type { NodeStackInfo } from '@shared/node-stack';

/** Display labels for site frameworks, shared across Sites and Site detail. A name, never translated (but {@link WORD_LABELS}). */
export const FRAMEWORK_LABELS: Record<string, string> = {
  laravel: 'Laravel',
  wordpress: 'WordPress',
  nextjs: 'Next.js',
  nuxtjs: 'Nuxt',
  vite: 'React · Vite',
  angular: 'Angular',
  node: 'Node',
  generic: 'Static',
  php: 'PHP',
  python: 'Python',
  django: 'Django',
  symfony: 'Symfony',
  react: 'React',
  proxy: 'Reverse proxy',
  'laravel-rust': 'Laravel (Rust)',
  'laravel-go': 'Laravel (Go)',
  hyde: 'HydePHP',
};

/** Labels that are ordinary words, by their i18n key: in the user's language when the caller passes `t`. */
const WORD_LABELS: Record<string, string> = { proxy: 'sites.newProxy' };

export type Translate = (key: string) => string;

export const frameworkLabel = (f: string, t?: Translate): string => (t && WORD_LABELS[f] ? t(WORD_LABELS[f]) : (FRAMEWORK_LABELS[f] ?? f));

/**
 * Picker options for a set of frameworks, alphabetical by the label the user
 * reads (so "Static" sorts under S, not under its `generic` key). A scrambled
 * list hid WordPress from a user for weeks (#169).
 */
export function frameworkPickerOptions<T extends string>(keys: readonly T[], t?: Translate): { value: T; label: string }[] {
  return keys
    .map((value) => ({ value, label: frameworkLabel(value, t) }))
    .sort((a, b) => a.label.localeCompare(b.label, 'en', { sensitivity: 'base' }));
}

/**
 * Site → Configuration → Framework choices. Every framework the daemon accepts
 * for a site, minus `proxy` (set from the Proxy section). Laravel for Rust / Go
 * were missing, so a detected Rust app showed "Select…" and could not be pinned.
 */
export const SITE_FRAMEWORK_CHOICES = [
  'laravel',
  'laravel-rust',
  'laravel-go',
  'hyde',
  'wordpress',
  'generic',
  'node',
  'nextjs',
  'nuxtjs',
  'vite',
  'angular',
] as const;

/**
 * The picker's options for one site: the choices, plus the site's current framework when it is not
 * one of them (a proxy site, a value an older version saved), so the select is never empty.
 */
export function siteFrameworkOptions(current: string, t?: Translate): { value: string; label: string }[] {
  const choices: readonly string[] = SITE_FRAMEWORK_CHOICES;
  return frameworkPickerOptions(choices.includes(current) || !current ? choices : [...choices, current], t);
}

/** Stack ids that have their own logo (see FrameworkLogo). */
const STACK_LOGOS = new Set(['statamic', 'codeigniter', 'symfony', 'cakephp', 'yii', 'drupal', 'joomla', 'processwire', 'slim', 'laravel', 'wordpress', 'php', 'flarum', 'phpbb']);

/**
 * What to show for a site: the folder-derived stack when it is more specific
 * than the serving framework (a CodeIgniter app is served as `generic`, but the
 * card should say CodeIgniter 4), else the framework label.
 */
/**
 * Stacks that refine a SERVING framework rather than a generic PHP site: a
 * Statamic app is served exactly like Laravel, but the card should say Statamic.
 */
const REFINES: Partial<Record<string, string>> = { statamic: 'laravel', bedrock: 'wordpress' };

/** True when the detected stack, not the framework, names this site. */
export function stackNamesSite(site: { framework: string; stack?: PhpStackInfo }): boolean {
  if (!site.stack || site.stack.id === 'static') return false;
  return site.framework === 'generic' || REFINES[site.stack.id] === site.framework;
}

export function siteStackLabel(site: { framework: string; stack?: PhpStackInfo; nodeStack?: NodeStackInfo }, t?: Translate): string {
  if (site.stack && stackNamesSite(site)) return site.stack.label;
  // A NestJS app is served as a plain Node site; name it by what it is.
  if (site.framework === 'node' && site.nodeStack) return site.nodeStack.label;
  return frameworkLabel(site.framework, t);
}

/** Logo id for a site, preferring the detected stack for generic PHP sites. */
export function siteLogoId(site: { framework: string; stack?: PhpStackInfo }): string {
  if (site.stack && stackNamesSite(site) && STACK_LOGOS.has(site.stack.id)) return site.stack.id;
  return frameworkLogoId(site.framework);
}

/** Served by a proxied dev server (a Laravel for Rust / Go app's `laravel dev` and HydePHP's `php hyde serve` included). */
export const NODE_FRAMEWORKS = new Set(['nextjs', 'nuxtjs', 'vite', 'angular', 'node', 'laravel-rust', 'laravel-go', 'hyde']);

/** Map a site `framework` string to a {@link FrameworkLogo} id. */
export function frameworkLogoId(framework: string): string {
  if (framework === 'laravel-rust' || framework === 'laravel-go') return 'laravel';
  if (framework in FRAMEWORK_LABELS) return framework;
  return 'generic';
}
