import type { TFunction } from 'i18next';
import { NODE_FRAMEWORKS } from '@/lib/framework';
import type { Site } from '@/lib/types';
import type { SitePhpFile } from '@shared/ipc';

interface SitePhp {
  php_version?: string;
  php_missing?: boolean;
}

/** The PHP a site runs on: its own version, or the default when that one isn't installed. */
export function runningPhp(site: SitePhp, defaultPhp: string | undefined): string | undefined {
  return (site.php_missing ? undefined : site.php_version) || defaultPhp;
}

export function sitePhpLabel(site: SitePhp, t: TFunction): string {
  if (!site.php_version) return t('siteDetail.phpDefault');
  return site.php_missing ? `PHP ${site.php_version} · ${t('serviceDetail.suffixMissing')}` : `PHP ${site.php_version}`;
}

/** The version picker's choices. A version the site is set to and that isn't installed is one, so the picker shows it. */
export function sitePhpOptions(site: SitePhp, installed: string[], t: TFunction): { value: string; label: string }[] {
  const missing = site.php_version && site.php_missing && !installed.includes(site.php_version);
  return [
    { value: '', label: t('siteDetail.phpDefault') },
    ...(missing ? [{ value: site.php_version!, label: sitePhpLabel(site, t) }] : []),
    ...installed.map((v) => ({ value: v, label: `PHP ${v}` })),
  ];
}

/** What a site's `.php-version` asks for, where the site runs another PHP. Null: nothing to say. */
export function phpFileDiffers(file: SitePhpFile | null | undefined, t: TFunction): string | null {
  if (!file || file.same || !file.runs) return null;
  return t(file.version ? 'siteDetail.phpFile.asks' : 'siteDetail.phpFile.asksMissing', { asks: file.asks, runs: file.runs });
}

/** What is said about a site that was just added from a folder with a `.php-version`. */
export function phpFileNotice(file: SitePhpFile | null | undefined, site: string, t: TFunction): string | null {
  if (file?.same) return t('siteDetail.phpFile.used', { site, version: file.version });
  return phpFileDiffers(file, t);
}

/**
 * The PHP the first-run wizard sets for a linked project, null to leave it: the user's own choice
 * always, `wanted` from the project's needs only where its .php-version didn't decide.
 */
export function wizardPhp(wanted: string | null | undefined, chosen: boolean, file: SitePhpFile | null): string | null {
  return wanted && (chosen || !file?.same) ? wanted : null;
}

type PoolSite = SitePhp & Pick<Site, 'framework' | 'enabled' | 'proxy_port' | 'dev_server'>;

/**
 * The sites one PHP version serves: the enabled ones set to it, and for the default version also
 * those with none, or with one that isn't installed. A Node or proxy site uses no PHP. The engine
 * names the same sites under PHP → Settings (php_cgi_workers).
 */
export function sitesOnPhp<T extends PoolSite>(sites: readonly T[], version: string, isDefault: boolean): T[] {
  return sites.filter(
    (s) =>
      s.enabled !== false &&
      !s.proxy_port &&
      !s.dev_server?.enabled &&
      s.framework !== 'proxy' &&
      !NODE_FRAMEWORKS.has(s.framework) &&
      (s.php_version && !s.php_missing ? s.php_version === version : isDefault),
  );
}
