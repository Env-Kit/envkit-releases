import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { RuntimeProgress } from '@shared/ipc';
import { envkit } from '@/lib/envkit';
import { ProgressBar } from '@/components/ui/primitives';
import { cn } from '@/lib/utils';

/** How long the finished card stays: a success briefly, a failure long enough to read. */
const DONE_MS = 4000;
const FAILED_MS = 9000;

/**
 * EnvKit's own progress for its install of the Microsoft Visual C++ runtime (Windows): the
 * engine runs it when PHP or a database fails to start for lack of the runtime, silent (no
 * Microsoft installer window), then starts it again. One calm card at the bottom inline-start
 * corner (toasts own the other one): what happens, a determinate bar while downloading, an
 * indeterminate one while checking and installing, and the outcome for a few seconds.
 */
export function RuntimeInstallProgress() {
  const { t } = useTranslation();
  const [step, setStep] = useState<RuntimeProgress | null>(null);
  const hide = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    const sub = envkit.runtime?.onProgress;
    if (!sub) return undefined;
    const off = sub((p) => {
      if (!p || typeof p.message !== 'string') return;
      if (hide.current) clearTimeout(hide.current);
      hide.current = null;
      setStep(p);
      if (p.phase === 'done' || p.phase === 'failed') {
        hide.current = setTimeout(() => setStep(null), p.phase === 'done' ? DONE_MS : FAILED_MS);
      }
    });
    return () => {
      off();
      if (hide.current) clearTimeout(hide.current);
    };
  }, []);

  if (!step) return null;
  const finished = step.phase === 'done' || step.phase === 'failed';
  const downloading = step.phase === 'download' && typeof step.percent === 'number';
  return (
    <div
      role="status"
      aria-live="polite"
      className={cn(
        'fixed bottom-4 start-4 z-50 w-[min(24rem,calc(100vw-2rem))] rounded-xl border bg-surface p-3 shadow-lg',
        step.phase === 'failed' ? 'border-danger/40' : 'border-border',
      )}
    >
      <div className="flex items-start justify-between gap-2">
        <p className="m-0 text-xs font-medium text-text-secondary">{t('runtime.vcTitle')}</p>
        {finished && (
          <button
            type="button"
            onClick={() => setStep(null)}
            className="text-xs text-text-secondary hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
          >
            {t('runtime.vcClose')}
          </button>
        )}
      </div>
      <p className="m-0 mt-1 text-sm leading-5 text-foreground break-words [overflow-wrap:anywhere]">{step.message}</p>
      {!finished && (
        <ProgressBar className="mt-2" percent={downloading ? (step.percent ?? 0) : undefined} indeterminate={!downloading} />
      )}
    </div>
  );
}
