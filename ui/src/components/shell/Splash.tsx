import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { EnvKitLogo } from '@/components/EnvKitLogo';
import { cn } from '@/lib/utils';
import { usePrefersReducedMotion } from '@/lib/use-prefers-reduced-motion';

/** How long the splash takes to fade once the app is ready (also in the class below). */
export const SPLASH_FADE_MS = 300;

/**
 * The launch screen: it covers the window until the first status arrives (or the launch fails),
 * then fades and is gone. A window that starts with a status (boot-snapshot.ts) never shows it.
 *
 * All motion is CSS and ends by itself (`.splash-fill` in styles/motion.css), so a slow launch
 * waits without a timer or a repaint. With reduced motion it leaves at once.
 */
export function Splash({ loading, message }: { loading: boolean; message: string }) {
  const { t } = useTranslation();
  const reduced = usePrefersReducedMotion();
  const [gone, setGone] = useState(!loading);

  // A timer, not `transitionend`: a hidden window may never run the transition.
  useEffect(() => {
    if (loading) {
      setGone(false);
      return;
    }
    const timer = window.setTimeout(() => setGone(true), reduced ? 0 : SPLASH_FADE_MS);
    return () => window.clearTimeout(timer);
  }, [loading, reduced]);

  if (gone && !loading) return null;
  return (
    <div
      data-splash={loading ? 'loading' : 'leaving'}
      className={cn(
        'fixed inset-0 z-[var(--z-overlay)] flex flex-col items-center justify-center gap-7 bg-background transition-opacity duration-300',
        !loading && 'pointer-events-none opacity-0',
      )}
    >
      <div className="flex items-center gap-3">
        <EnvKitLogo className="h-8 w-auto" />
        <span className="text-3xl font-semibold tracking-[-0.02em] text-foreground">EnvKit</span>
      </div>
      <div className="flex w-56 flex-col items-center gap-2.5">
        {/* It only says that work goes on, so a screen reader gets the message and no percentage. */}
        <div aria-hidden className="h-[3px] w-full overflow-hidden rounded-full bg-surface-raised">
          <div className={cn('splash-fill h-full w-full origin-left rounded-full bg-primary rtl:origin-right', !loading && 'is-done')} />
        </div>
        <p role="status" className="h-4 text-xs text-text-muted">
          {message || t('boot.starting')}
        </p>
      </div>
    </div>
  );
}
