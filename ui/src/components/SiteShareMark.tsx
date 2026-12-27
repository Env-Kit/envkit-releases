import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useTooltip } from '@/components/ui/Tooltip';
import { envkit } from '@/lib/envkit';
import { relativeTime } from '@/lib/cron-describe';
import { cn } from '@/lib/utils';
import { providerNameKey } from '@/pages/site-detail/SharePicker';
import type { ShareState } from '@shared/ipc';

/** Sites with a share running, by name. Pushed state only, no poll. */
export function useRunningShares(): Map<string, ShareState> {
  const [shares, setShares] = useState<Map<string, ShareState>>(() => new Map());
  useEffect(() => {
    let alive = true;
    const apply = (list: ShareState[]) => {
      if (!alive) return;
      setShares(new Map(list.filter((s) => (s.status === 'live' || s.status === 'reconnecting') && s.url).map((s) => [s.site, s])));
    };
    void envkit.share.state().then(apply);
    const off = envkit.share.onChanged(apply);
    return () => {
      alive = false;
      off();
    };
  }, []);
  return shares;
}

/**
 * The mark on a site's card while it is public on the internet. The ring keeps
 * going so a share isn't forgotten (none with reduced motion). Hover or focus says
 * where it is shared; a click opens the public link.
 */
export function SiteShareMark({ share, className }: { share: ShareState; className?: string }) {
  const { t, i18n } = useTranslation();
  const reconnecting = share.status === 'reconnecting';
  const { triggerProps, tooltip } = useTooltip(
    <span className="flex max-w-[17rem] flex-col gap-1 py-1 font-normal">
      <span className="font-semibold">{reconnecting ? t('sites.shareMark.reconnecting') : t('sites.shareMark.title')}</span>
      <span dir="ltr" className="break-all text-start font-mono">
        {share.hostname}
      </span>
      <span className="opacity-75">
        {t(providerNameKey(share.provider))} · {share.auth ? t('sites.shareMark.password') : t('sites.shareMark.open')}
      </span>
      <span className="opacity-75">
        {t('sites.shareMark.since', { time: relativeTime(share.startedAt, i18n.language) })} ·{' '}
        {share.expiresAt
          ? t('siteDetail.share.duration.stops', { time: relativeTime(share.expiresAt, i18n.language) })
          : t('sites.shareMark.noEnd')}
      </span>
      <span className="mt-0.5 border-t border-background/20 pt-1 opacity-75">{t('sites.shareMark.click')}</span>
    </span>,
  );
  return (
    <>
      <button
        type="button"
        {...triggerProps}
        aria-label={t('sites.shareMark.aria', { host: share.hostname })}
        onClick={() => void envkit.shell.openExternal(share.url)}
        className={cn(
          'flex size-6 items-center justify-center rounded-full focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
          reconnecting ? 'text-warning' : 'text-primary',
          className,
        )}
      >
        <span className="share-beacon relative flex size-4 items-center justify-center">
          <svg viewBox="0 0 24 24" className="relative size-4" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round" aria-hidden>
            <circle cx="12" cy="12" r="10" />
            <path d="M2 12h20" />
            <path d="M12 2a15 15 0 0 1 0 20 15 15 0 0 1 0-20" />
          </svg>
        </span>
      </button>
      {tooltip}
    </>
  );
}
