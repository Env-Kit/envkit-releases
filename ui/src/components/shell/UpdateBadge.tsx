import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { openUpdateNotice } from '@/components/UpdateNotice';
import { envkit } from '@/lib/envkit';
import { useUpdateStatus } from '@/lib/use-update-status';
import { useToast } from '@/lib/toast';
import { prettifyError } from '@/lib/pretty-error';
import { cn } from '@/lib/utils';

/**
 * Every state the chip renders. `current` is the resting state: the running
 * version in a quiet chip (the chip is always present, so the version is always
 * one glance away); `checking` is the same chip while a check is in flight.
 */
export type UpdateBadgeState =
  | 'current'
  | 'checking'
  | 'available'
  | 'downloading'
  | 'downloaded'
  | 'failed';

/**
 * Pure visual half, so the three states can be rendered side by side in a
 * harness without an updater. Sized for the 38px titlebar (`--titlebar-h`):
 * the chip sets its own 24px height and centers, unlike the h-full window
 * controls beside it.
 */
export function UpdateBadgeView({
  state,
  version,
  percent = 0,
  label,
  title,
  onClick,
}: {
  state: UpdateBadgeState;
  version?: string;
  percent?: number;
  label: string;
  title: string;
  onClick?: () => void;
}) {
  const ready = state === 'downloaded';
  const failed = state === 'failed';
  const available = state === 'available';
  const quiet = state === 'current' || state === 'checking';
  return (
    <button
      type="button"
      // The titlebar is a drag region; every interactive child must opt out or
      // it renders correctly and is unclickable on Windows.
      className={cn(
        'app-no-drag relative flex h-6 items-center gap-1.5 overflow-hidden rounded-full border ps-2 pe-2.5 text-xs transition-colors',
        'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
        ready || available
          ? 'border-primary/40 bg-primary/15 text-primary hover:bg-primary/20'
          : failed
            ? 'border-danger/40 bg-danger/10 text-danger hover:bg-danger/15'
            : quiet
              ? 'border-border/60 bg-surface/40 text-text-secondary hover:border-border hover:bg-surface hover:text-foreground'
              : 'border-border bg-surface/60 text-text-secondary hover:bg-surface hover:text-foreground',
        onClick ? '' : 'cursor-default',
      )}
      title={title}
      aria-label={title}
      onClick={onClick}
    >
      {/* Downloading: the chip itself is the progress track. Compositor-only
          scaleX driven by pushed progress events — no timer, no spinner, so an
          idle-but-downloading window costs no CPU. */}
      {state === 'downloading' && (
        <motion.span
          aria-hidden
          className="absolute inset-y-0 start-0 w-full origin-left bg-primary/25 rtl:origin-right"
          initial={false}
          animate={{ scaleX: Math.max(0.02, Math.min(1, percent / 100)) }}
          transition={{ duration: 0.3, ease: 'easeOut' }}
        />
      )}
      <span className="relative flex items-center gap-1.5">
        {ready ? (
          <span aria-hidden className="size-1.5 rounded-full bg-primary" />
        ) : available ? (
          // A new version: the dot pulses so the chip reads as "changed" even
          // for someone who never looks at the titlebar text (motion-safe only).
          <span aria-hidden className="relative flex size-1.5">
            <span className="absolute inset-0 rounded-full bg-primary motion-safe:animate-ping" />
            <span className="relative size-1.5 rounded-full bg-primary" />
          </span>
        ) : quiet ? (
          <Icon
            name="refresh"
            size={11}
            className={state === 'checking' ? 'motion-safe:animate-spin' : 'opacity-70'}
          />
        ) : (
          <Icon
            name={failed ? 'refresh' : 'download'}
            size={12}
            className={state === 'downloading' ? 'text-primary' : ''}
          />
        )}
        {label && <span className="font-medium">{label}</span>}
        {/* A version / percent is LTR text whatever the UI language — without
            dir it reorders under RTL ("beta.11-0.33.0"). */}
        {state === 'downloading' ? (
          <span dir="ltr" className="font-mono text-2xs tabular-nums text-text-muted">
            {Math.round(percent)}%
          </span>
        ) : (
          // The ready state carries no version: "Restart to update" already says
          // everything, and the pair overflows the 38px chrome.
          version && (
            <span dir="ltr" className="font-mono text-2xs text-text-muted">
              {version}
            </span>
          )
        )}
      </span>
    </button>
  );
}

/**
 * The version chip in the titlebar, left of the language switcher. It is ALWAYS
 * rendered: at rest it shows the running version quietly (click = check now);
 * once a newer release is known it turns brand-tinted with a pulsing dot and
 * the new version, and clicking opens the update dialog. It is deliberately
 * independent of the dialog's dismissal: pressing Later there hides the dialog,
 * and this stays — clicking it brings the dialog back.
 *
 * An `error` shows as failed ONLY once the user opted in (`engaged`): a download
 * they asked for that fails must stay reachable. A passive background check that
 * errors falls back to the quiet version chip (Settings covers it).
 *
 * In an unpackaged dev run (`supported` false) the chip is the version only.
 */
export function UpdateBadge({ className }: { className?: string }) {
  const { t } = useTranslation();
  const { status, supported, engaged, current } = useUpdateStatus();
  const toast = useToast();

  if (!current) return null;
  const raw = status?.state;
  // A required update (main/update-policy.ts) is never quiet: its failure shows
  // even without an opt-in, and the chip says so while it is pending.
  const required = Boolean(status && 'required' in status && status.required);
  const state: UpdateBadgeState =
    raw === 'available' || raw === 'downloading' || raw === 'downloaded'
      ? raw
      : raw === 'error' && (engaged || required)
        ? 'failed'
        : raw === 'checking'
          ? 'checking'
          : 'current';

  const quiet = state === 'current' || state === 'checking';
  // Quiet: the version IS the label. Available: the NEW version next to "Update".
  // Ready/failed show the label only — the pair overflows the 38px chrome.
  const version = quiet
    ? current
    : status?.state === 'available'
      ? status.version
      : undefined;
  const label =
    state === 'downloaded'
      ? t('update.badge.ready')
      : state === 'failed'
        ? t('update.badge.failed')
        : state === 'checking'
          ? t('update.badge.checking')
          : state === 'current'
            ? ''
            : required
              ? t('update.badge.required')
              : t('update.badge.available');
  const title =
    state === 'downloaded'
      ? t('update.readyTitle')
      : state === 'downloading'
        ? t('update.downloadingTitle')
        : state === 'failed'
          ? t('update.errorTitle')
          : state === 'checking'
            ? t('update.badge.checkingTitle')
            : state === 'current'
              ? supported
                ? t('update.badge.currentTitle', { version: current })
                : t('update.badge.devTitle', { version: current })
              : required
                ? t('update.requiredTitle')
                : t('update.title');

  const onClick = !supported
    ? undefined
    : state === 'current'
      ? // A check the user asked for answers: "up to date" or why it could not check.
        () =>
          void envkit.update
            .check()
            .then((s) => {
              if (s?.state === 'not-available') toast.success(t('settings.updates.upToDate'));
            })
            .catch((err) => toast.error(prettifyError(err), { reported: false }))
      : state === 'checking'
        ? undefined
        : openUpdateNotice;

  return (
    <span className={className}>
      <UpdateBadgeView
        state={state}
        version={version}
        percent={status?.state === 'downloading' ? status.percent : 0}
        label={label}
        title={title}
        onClick={onClick}
      />
    </span>
  );
}
