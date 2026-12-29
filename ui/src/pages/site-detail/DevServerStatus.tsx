import { useTranslation } from 'react-i18next';
import { Callout, type StatusState } from '@/components/ui/primitives';
import { tEngine } from '@/lib/engine-i18n';
import type { SiteDetail } from '@/lib/types';

type DevStatus = SiteDetail['devServerStatus'];

/** Busy key of the page's Start and Restart. */
export const devRestartKey = (siteName: string) => `devserver-restart-${siteName}`;

/**
 * Busy key of a save: one that leaves the dev server on also starts it, one that doesn't only stores.
 * Every page sees the busy keys, so what is added to the name is set off by a `:`, which no site
 * name has: `shop-next` can be a site of its own.
 */
export const devSaveKey = (siteName: string, starts: boolean) => `site-devserver${starts ? '-start' : ''}:${siteName}`;

/** Busy keys of the saves that start the dev server: the one that waits for its start, and the next, which replaces that start. */
const devStartKeys = (siteName: string) => [devSaveKey(siteName, true), `${devSaveKey(siteName, true)}:next`];

/**
 * The busy key for a save now, or null while it has to wait. Only a start may be under way
 * beside it (that one can take minutes); the engine ends it for the newer save.
 */
export function freeDevSaveKey(siteName: string, starts: boolean, isBusy: (key: string) => boolean): string | null {
  const stores = devSaveKey(siteName, false);
  if (isBusy(stores)) return null;
  return starts ? (devStartKeys(siteName).find((key) => !isBusy(key)) ?? null) : stores;
}

/** Is an action of the page bringing the dev server up right now? */
export const devServerStarting = (siteName: string, isBusy: (key: string) => boolean) =>
  isBusy(devRestartKey(siteName)) || devStartKeys(siteName).some(isBusy);

/**
 * What the page says about the dev server. A start answers only once the server is up or given up
 * on (minutes), and the page still holds the status from before it: "failed" from the last try.
 */
export function devServerState(status: DevStatus, starting: boolean): string {
  return starting ? 'starting' : (status?.state ?? 'stopped');
}

export function devServerTone(state: string): StatusState {
  return state === 'running' || state === 'starting' || state === 'error' ? state : 'stopped';
}

/** The strip under the buttons: that it failed, and why in the engine's own words. */
export function DevServerFailure({ status, state }: { status: DevStatus; state: string }) {
  const { t } = useTranslation();
  if (state !== 'error') return null;
  const reason = status?.message?.trim();
  return (
    <Callout tone="danger" flush role="alert" title={reason ? t('siteDetail.devServerFailed') : undefined}>
      {reason ? (
        <span className="block max-h-48 overflow-auto whitespace-pre-wrap break-words" dir="auto">{tEngine(reason)}</span>
      ) : (
        t('siteDetail.devServerFailed')
      )}
    </Callout>
  );
}
