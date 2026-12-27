import { useTranslation } from 'react-i18next';
import { CopyButton } from '@/components/ui/CopyButton';
import { NewDot } from '@/components/ui/primitives';
import { QrCode } from '@/components/ui/QrCode';
import { useSeenAfterVisit } from '@/lib/seen-feature';

/** The link of a running share: to copy, and as a QR code for a phone. The code never carries the login. */
export function ShareLink({ url, locked }: { url: string; locked: boolean }) {
  const { t } = useTranslation();
  const { seen } = useSeenAfterVisit('feat-share-qr'); // new in 1.0.16
  return (
    <>
      <div className="flex items-center gap-1.5 rounded-lg border border-border bg-background px-3 py-2">
        {/* Wrapped, not truncated: a quick tunnel's random words ARE the link. */}
        <span dir="ltr" className="selectable min-w-0 flex-1 break-all font-mono text-sm text-foreground" title={url}>
          {url}
        </span>
        <CopyButton
          size="default"
          value={url}
          label={t('siteDetail.share.copy')}
          toast={t('siteDetail.share.copied')}
          failToast={t('sites.copyFailed')}
        />
      </div>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        <QrCode value={url} label={t('siteDetail.share.qrLabel')} className="shrink-0" />
        <div className="flex min-w-32 flex-1 flex-col gap-1">
          <p className="flex items-center gap-2 text-sm font-medium text-foreground">
            {t('siteDetail.share.qrTitle')}
            {!seen && <NewDot title={t('nav.newFeature')} />}
          </p>
          <p className="text-xs text-text-secondary">{t('siteDetail.share.qrHint')}</p>
          {locked && <p className="text-xs text-text-secondary">{t('siteDetail.share.qrLogin')}</p>}
        </div>
      </div>
    </>
  );
}
