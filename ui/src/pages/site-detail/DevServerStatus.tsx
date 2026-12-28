import { useTranslation } from 'react-i18next';
import { Callout, type StatusState } from '@/components/ui/primitives';
import { tEngine } from '@/lib/engine-i18n';
import type { SiteDetail } from '@/lib/types';

type DevStatus = SiteDetail['devServerStatus'];

/** Busy key of the page's Start and Restart. */
export const devRestartKey = (siteName: string) => `devserver-restart-${siteName}`;

/** Busy key of a save: one that leaves the dev server on also starts it, one that doesn't only stores. */
export const devSaveKey = (siteName: string, starts: boolean) => `site-devserver-${starts ? 'start-' : ''}${siteName}`;

/** Is an action of the page bringing the dev server up right now? */
export const devServerStarting = (siteName: string, isBusy: (key: string) => boolean) =>
  isBusy(devRestartKey(siteName)) || isBusy(devSaveKey(siteName, true));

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
