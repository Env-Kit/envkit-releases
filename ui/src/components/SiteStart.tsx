import { useId } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Button, NewDot, StatusPill } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useStore } from '@/lib/store';
import { cn } from '@/lib/utils';

/** The seen-feature id of a parked project's Start. New in 1.0.16: remove the dot after 1.0.18. */
export const PARKED_START_FEATURE = 'feat-sites-parked-start';

function useStartsInProduction(): boolean {
  return useStore().config?.general?.default_serve_mode === 'prod';
}

export function useStartHint(): string {
  const { t } = useTranslation();
  return t(useStartsInProduction() ? 'sites.parked.startsProd' : 'sites.parked.starts');
}

/**
 * Start for a project auto-park found in the projects folder (`not_ready === 'start'`): EnvKit
 * has run none of its code, and this button is what lets it: it turns the dev server on, or, with
 * production as the default, builds the project and serves that build. The text that says so
 * (`useStartHint`) belongs beside it.
 */
export function SiteStartButton({ siteName, onChanged, onUsed, primary, describedBy }: { siteName: string; onChanged?: () => void; onUsed?: () => void; primary?: boolean; describedBy?: string }) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const production = useStartsInProduction();
  const key = `start-${siteName}`;
  return (
    <Button
      size="sm"
      variant={primary ? 'primary' : undefined}
      aria-describedby={describedBy}
      busy={isBusy(key)}
      onClick={() => {
        onUsed?.();
        void runAction({
          key,
          label: t('sites.parked.start'),
          startToast: false,
          successToast: false,
          run: async () => {
            try {
              if (production) await envkit.sitesActions.setServeMode(siteName, 'prod');
              else await envkit.sitesActions.setDevServer(siteName, { enabled: true, mode: 'dev' });
            } finally {
              // Also after an error: a dev server that didn't come up is on all the same, and the
              // site shows its state and log from here on.
              await refresh();
              onChanged?.();
            }
          },
        });
      }}
    >
      {!isBusy(key) && <Icon name="play" size={14} />}
      <span>{t('sites.parked.start')}</span>
    </Button>
  );
}

/** The Sites card's row for it: "Not started", Start and what Start does, where a sleeping site has Wake. */
export function SiteNotStartedControls({
  siteName,
  isNew,
  onUsed,
  onChanged,
  className,
}: {
  siteName: string;
  /** The one card of the page that carries the "new" dot. */
  isNew?: boolean;
  onUsed?: () => void;
  onChanged?: () => void;
  className?: string;
}) {
  const { t } = useTranslation();
  const hintId = useId();
  const startHint = useStartHint();
  return (
    <div className={cn('flex min-w-0 flex-col gap-1.5', className)}>
      <div className="flex min-w-0 items-center gap-2">
        <StatusPill state="muted" className="max-w-full">
          <span className="truncate">{t('sites.notReady.start')}</span>
        </StatusPill>
        <SiteStartButton siteName={siteName} onChanged={onChanged} onUsed={onUsed} describedBy={hintId} />
        {isNew && <NewDot title={t('nav.newFeature')} />}
      </div>
      <p id={hintId} className="text-xs text-text-secondary">
        {startHint}
      </p>
    </div>
  );
}
