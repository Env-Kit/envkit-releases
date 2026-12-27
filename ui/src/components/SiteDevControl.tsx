import { useTranslation } from 'react-i18next';
import { useNavigate } from 'react-router-dom';
import { Spinner } from '@/components/ui/primitives';
import { useTooltip } from '@/components/ui/Tooltip';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { openDevServerLog } from '@/lib/logs-helpers';
import { siteDevView, siteScriptsPath } from '@/lib/site-dev';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import { SITE_DEV_SCRIPT, type SiteDevStatus } from '@shared/site-dev-control';

const TONES = {
  running: 'border-success/40 text-success',
  error: 'border-danger/40 text-danger',
  neutral: 'border-border text-text-secondary',
} as const;

const SEGMENT =
  'inline-flex h-full min-w-0 items-center gap-1.5 px-2.5 transition-colors hover:bg-surface focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60 disabled:pointer-events-none disabled:opacity-60';

/** Busy keys shared with the card's overflow menu. */
export const devActionKey = (siteName: string) => `site-dev-${siteName}`;

/** Open the dev process output: the pop-out log (dev server) or the Scripts page (dev script). */
export function useShowDevOutput() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const toast = useToast();
  const { runAction } = useAction();
  return (siteName: string, status: SiteDevStatus) => {
    if (status.kind === 'script') {
      navigate(siteScriptsPath(siteName, SITE_DEV_SCRIPT));
      return;
    }
    void runAction({
      key: `site-dev-output-${siteName}`,
      successToast: false,
      run: async () => {
        if (!(await openDevServerLog(siteName))) toast.info(t('siteDetail.devOutputEmpty'));
      },
    });
  };
}

/**
 * The Sites card's dev control: one compact control in the card's status row.
 * Stopped shows only "Start dev"; running/failed show the state (which opens
 * the output) plus Stop/Start; a Vite started outside EnvKit shows as running
 * with nothing to press. Node sites drive the managed dev server, PHP sites
 * their `dev` script run — the same engine calls the site page uses.
 */
export function SiteDevControl({
  siteName,
  status,
  devServerEnabled,
  onChanged,
  onUsed,
}: {
  siteName: string;
  status: SiteDevStatus;
  /** Node sites: `dev_server.enabled` (Start enables it the first time, as on the site page). */
  devServerEnabled: boolean;
  /** Re-read statuses right after a start/stop. */
  onChanged: () => void;
  /** Any press (start/stop, open output) — clears the Sites list's "new" dot. */
  onUsed?: () => void;
}) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const showOutput = useShowDevOutput();
  const view = siteDevView(status);
  const key = devActionKey(siteName);
  const busy = isBusy(key);

  const hint = view.hintKey
    ? t(`sites.dev.${view.hintKey}`, { code: status.exitCode ?? '' })
    : view.canShowOutput
      ? t('sites.dev.showOutput')
      : undefined;
  const statusTip = useTooltip(hint);
  const actionLabel = view.actionLabelKey ? t(`sites.dev.${view.actionLabelKey}`) : undefined;
  const actionTip = useTooltip(view.labelKey ? actionLabel : undefined);

  const act = () => {
    if (!view.action) return;
    onUsed?.();
    const starting = view.action === 'start';
    void runAction({
      key,
      label: actionLabel,
      startToast: false,
      successToast: false,
      run: async () => {
        if (status.kind === 'devServer') {
          if (!starting) await envkit.site.stopDevServer(siteName);
          else if (devServerEnabled) await envkit.site.restartDevServer(siteName);
          else {
            await envkit.sitesActions.setDevServer(siteName, { enabled: true });
            await refresh();
          }
        } else if (starting) {
          await envkit.site.startScriptRun(siteName, SITE_DEV_SCRIPT);
        } else {
          await envkit.site.stopScriptRun(siteName, SITE_DEV_SCRIPT);
        }
      },
    }).finally(onChanged);
  };

  const statusInner = (
    <>
      {view.tone === 'error' ? (
        <Icon name="dismiss" size={12} className="shrink-0" aria-hidden />
      ) : (
        <span className="size-1.5 shrink-0 rounded-full bg-current" aria-hidden />
      )}
      <span className="truncate">{view.labelKey ? t(`sites.dev.${view.labelKey}`) : ''}</span>
    </>
  );

  return (
    <div
      role="group"
      aria-label={t('sites.dev.group')}
      className={cn(
        // A small button's shape, like the usage control beside it and the card's buttons below.
        'inline-flex h-8 min-w-0 max-w-full items-center overflow-hidden rounded-md border bg-surface/40 text-xs font-medium',
        TONES[view.tone],
      )}
    >
      {view.labelKey &&
        (view.canShowOutput ? (
          <button
            type="button"
            className={SEGMENT}
            aria-label={`${t(`sites.dev.${view.labelKey}`)}. ${hint ?? ''}`}
            onClick={() => {
              onUsed?.();
              showOutput(siteName, status);
            }}
            {...statusTip.triggerProps}
          >
            {statusInner}
          </button>
        ) : (
          <span
            role="status"
            tabIndex={0}
            className="inline-flex min-w-0 items-center gap-1.5 px-2.5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60"
            aria-label={`${t(`sites.dev.${view.labelKey}`)}. ${hint ?? ''}`}
            {...statusTip.triggerProps}
          >
            {statusInner}
          </span>
        ))}
      {view.labelKey && view.action && <span aria-hidden className="h-3.5 w-px shrink-0 bg-current opacity-25" />}
      {view.action && (
        <button
          type="button"
          className={cn(SEGMENT, view.labelKey ? 'px-2' : '', view.action === 'stop' && 'hover:text-danger')}
          disabled={busy}
          aria-busy={busy || undefined}
          aria-label={actionLabel}
          onClick={act}
          {...actionTip.triggerProps}
        >
          {busy ? (
            <Spinner className="size-3" />
          ) : (
            <Icon name={view.action === 'stop' ? 'stop' : 'play'} size={12} className="shrink-0" aria-hidden />
          )}
          {!view.labelKey && (
            <span className="truncate">
              {busy ? t('sites.dev.starting') : t('sites.dev.start')}
            </span>
          )}
        </button>
      )}
      {statusTip.tooltip}
      {actionTip.tooltip}
    </div>
  );
}
