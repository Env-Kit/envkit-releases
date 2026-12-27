import type { SiteDetail } from './types';

/**
 * What a HydePHP site's address shows: its live preview, the site it was built into, or nothing
 * yet (`off`: linked but not prepared, or the preview turned off; `failed`: it could not start).
 */
export type HydeState = 'live' | 'built' | 'off' | 'failed';

export function hydeState(site: Pick<SiteDetail, 'dev_server' | 'devServerStatus'>): HydeState {
  if (site.dev_server?.mode === 'prod') return 'built';
  if (!site.dev_server?.enabled) return 'off';
  const state = site.devServerStatus?.state;
  return state === 'error' || state === 'failed' ? 'failed' : 'live';
}
