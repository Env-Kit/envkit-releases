import type { EnvKitAPI } from '@shared/ipc';

/** Every release (never `/releases/latest`: that served classic while the new app was not "latest"). */
export const RELEASES_PAGE_URL = 'https://github.com/Env-Kit/envkit-releases/releases';

/**
 * "Download the latest version" exists only in the new app: its window finds the newest release
 * by itself, with no engine (desktop open_latest_download). Classic has no such API, so the
 * action is not drawn there.
 */
export function canDownloadLatest(api: Pick<EnvKitAPI, 'update'>): boolean {
  return typeof api.update?.openLatestDownload === 'function';
}

/** Open the newest installer for this OS; the releases page when even that call fails. */
export async function openLatestDownload(api: Pick<EnvKitAPI, 'update' | 'shell'>): Promise<void> {
  const open = api.update?.openLatestDownload;
  if (typeof open !== 'function') return;
  try {
    await open();
  } catch {
    await api.shell.openExternal(RELEASES_PAGE_URL).catch(() => {});
  }
}
