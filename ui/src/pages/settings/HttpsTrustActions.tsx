import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/primitives';

/**
 * Settings → HTTPS actions. Untrusted: the primary "Trust SSL certificate".
 * Trusted: a calm secondary "Trust again" that re-runs the same trust step,
 * because "trusted" only means the CA is in the OS store — a browser can still
 * reject the site (#156), and a disabled button left no way out. Beside it the
 * way back: take the CA out of the store again.
 */
export function HttpsTrustActions({
  trusted,
  onTrust,
  onUntrust,
}: {
  trusted: boolean;
  onTrust: () => void;
  onUntrust: () => void;
}) {
  const { t } = useTranslation();
  if (!trusted) {
    return (
      <Button variant="primary" size="sm" className="w-fit" onClick={onTrust}>
        {t('settings.https.trust')}
      </Button>
    );
  }
  return (
    <div className="flex flex-col gap-1">
      <div className="flex flex-wrap items-center gap-2">
        <Button size="sm" onClick={onTrust}>
          {t('settings.https.trustAgain')}
        </Button>
        <Button size="sm" variant="ghost" onClick={onUntrust}>
          {t('settings.https.untrust')}
        </Button>
      </div>
      <p className="text-xs text-text-muted">{t('settings.https.trustAgainHint')}</p>
    </div>
  );
}
