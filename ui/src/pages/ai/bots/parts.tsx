import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import type { RunRecord } from '@shared/ai-ops';
import { Icon } from '@/components/Icon';
import { cn } from '@/lib/utils';
import type { BotDef } from './bots';

/** The bot's face: a calm tinted glyph on a raised tile (no glow, no gradient). */
export function BotAvatar({ bot, size = 'md' }: { bot: BotDef; size?: 'md' | 'sm' }) {
  return (
    <span
      aria-hidden
      className={cn(
        'flex shrink-0 items-center justify-center rounded-xl bg-surface-raised ring-1 ring-inset ring-border',
        size === 'md' ? 'size-10' : 'size-8',
        bot.tint,
      )}
    >
      <Icon name={bot.icon} size={size === 'md' ? 19 : 16} />
    </span>
  );
}

export type RunState = NonNullable<RunRecord['outcome']> | 'running' | 'cancelled';

export function runState(run: RunRecord): RunState {
  if (run.status === 'running') return 'running';
  if (run.status === 'cancelled') return 'cancelled';
  return run.outcome ?? 'failed';
}

const STATE_CLASS: Record<RunState, string> = {
  verified: 'text-success',
  clean: 'text-success',
  analyzed: 'text-text-secondary',
  unverified: 'text-warning',
  failed: 'text-danger',
  running: 'text-primary',
  cancelled: 'text-text-muted',
};

const STATE_GLYPH: Record<RunState, string> = {
  verified: '✓',
  clean: '✓',
  analyzed: '•',
  unverified: '⚠',
  failed: '✕',
  running: '…',
  cancelled: '–',
};

/** Outcome as glyph + word, never color alone (Status-Plus-Label rule). */
export function OutcomeLabel({ run }: { run: RunRecord }) {
  const { t } = useTranslation();
  const s = runState(run);
  return (
    <span className={cn('inline-flex items-center gap-1', STATE_CLASS[s])}>
      <span aria-hidden>{STATE_GLYPH[s]}</span>
      {t(`ai.bots.outcome.${s}`)}
    </span>
  );
}

/** "2 hours ago" in the UI language. */
export function useRelativeTime(): (epochMs: number) => string {
  const { i18n } = useTranslation();
  const rtf = new Intl.RelativeTimeFormat(i18n.language, { numeric: 'auto' });
  return (ms) => {
    const m = Math.max(0, Math.round((Date.now() - ms) / 60_000));
    if (m < 60) return rtf.format(-m, 'minute');
    if (m < 60 * 24) return rtf.format(-Math.round(m / 60), 'hour');
    return rtf.format(-Math.round(m / (60 * 24)), 'day');
  };
}

export function Chip({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <span
      className={cn(
        'inline-flex h-[22px] items-center gap-1 rounded-full border border-pill-neutral bg-surface/30 px-2 text-xs leading-none text-text-secondary',
        className,
      )}
    >
      {children}
    </span>
  );
}

export { errorMessage } from '@/lib/error-text';
