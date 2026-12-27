import { httpsAuthority, httpsUrl } from '@shared/site-url';
import type { DevConfig } from '../../../shared/config-types';
import { webServerPorts } from '../../../shared/web-server';
import type { AppConfig } from './types';

/** The active web server's HTTPS port from the store's config (443 until it loads). */
export function configHttpsPort(config: AppConfig | null): number {
  return config?.services ? webServerPorts(config as unknown as DevConfig).ssl_port : 443;
}

/** A host as an address names it: with the HTTPS port when it isn't 443. */
export function siteAuthority(hostname: string, config: AppConfig | null): string {
  return httpsAuthority(hostname, configHttpsPort(config));
}

/** Where a site opens: the engine's `url`, which already carries the port. */
export function siteUrl(site: { hostname: string; url?: string }): string {
  return site.url ?? httpsUrl(site.hostname, 443);
}
