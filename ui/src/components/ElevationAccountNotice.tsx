import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Callout } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import type { ElevationStatus } from '@shared/ipc';

const DISMISS_KEY = 'envkit.elevation.accountNotice.dismissed';

/**
 * One-time notice for #140: UAC elevated EnvKit under a DIFFERENT (admin)
 * account than the one that launched it, so sites, editors and browsers
 * resolve in the admin's profile. Offers the fix in one click — "run as
 * current user" — instead of an environment variable nobody can find.
 */
export function ElevationAccountNotice() {
  const { t } = useTranslation();
  const [status, setStatus] = useState<ElevationStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState(false);

  useEffect(() => {
    if (envkit.platform !== 'win32') return;
    if (localStorage.getItem(DISMISS_KEY) === '1') return;
    void envkit.elevation
      .status()
      .then(setStatus)
      .catch(() => setStatus(null));
  }, []);

  if (!status?.accountMismatch || status.runAsUser || status.envOptOut) return null;

  const dismiss = () => {
    localStorage.setItem(DISMISS_KEY, '1');
    setStatus(null);
  };

  const enable = async () => {
    setBusy(true);
    try {
      await envkit.elevation.setRunAsUser(true);
      setDone(true);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      role="status"
      aria-live="polite"
      className="pointer-events-auto fixed inset-x-0 bottom-0 z-[var(--z-toast)] flex justify-center px-4 pb-4"
    >
      {/* An opaque base under the Callout's tint: the notice floats over the page. */}
      <div className="w-full max-w-xl rounded-lg bg-popover shadow-lg">
        <Callout
          tone="warning"
          title={t('elevationNotice.title')}
          onDismiss={dismiss}
          dismissLabel={t('announcement.dismiss')}
        >
          <p className="leading-relaxed">
            {done
              ? t('elevationNotice.done')
              : t('elevationNotice.body', { launchedBy: status.launchedBy, runningAs: status.runningAs })}
          </p>
          <div className="mt-2.5 flex min-w-0 items-center gap-2">
            {done ? (
              <Button size="sm" variant="primary" onClick={() => void envkit.elevation.restartAsUser()}>
                {t('elevationNotice.restart')}
              </Button>
            ) : (
              <>
                <Button
                  size="sm"
                  variant="primary"
                  disabled={busy}
                  onClick={() => void enable()}
                  className="min-w-0 shrink"
                >
                  <span className="truncate">{t('elevationNotice.runAsUser', { user: status.launchedBy })}</span>
                </Button>
                <Button size="sm" variant="ghost" onClick={dismiss}>
                  {t('elevationNotice.keep')}
                </Button>
              </>
            )}
          </div>
        </Callout>
      </div>
    </div>
  );
}
