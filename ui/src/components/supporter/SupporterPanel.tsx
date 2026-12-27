import { useEffect, useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { Modal } from '@/components/ui/Modal';
import { Button, Input } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { useStore } from '@/lib/store';
import type { AppConfig } from '@/lib/types';
import { useSupportConfig } from '@/lib/use-support';
import { Icon } from '@/components/Icon';
import { supportGoalView } from '@/lib/support';
import { ENVKIT_DISCORD_URL } from '@/lib/constants';
import { useTheme } from '@/lib/theme';
import { cn } from '@/lib/utils';
import {
  SUPPORTER_THEMES,
  THEME_SWATCHES,
  applySupporterTheme,
  chooseSupporterIcon,
  chooseSupporterTheme,
  closeSupporterPanel,
  loadSupporter,
  setSupporterActivateOpen,
  useSupporter,
  verifySupporterEmail,
  type SupporterThemeId,
} from '@/lib/supporter';
import { ThemePicker, ThemePreview, ThemeWindow } from './ThemePicker';
import { AppIconPicker } from './AppIconPicker';

// The Ko-fi page when the remote support config is off (offline, telemetry off).
export const KOFI_URL = 'https://ko-fi.com/envkit';

type Check = 'idle' | 'checking' | 'not_found' | 'device_limit' | 'offline' | 'rate_limited' | 'unavailable' | 'invalid_email' | 'invalid_token';

/**
 * The inline activation: "Already supported? Activate" folds open IN PLACE into the Ko-fi email and
 * an Activate button → POST /public/supporter/verify (the daemon's supporter.verify). Its real
 * answers show inline under the field; on success the supporter state flips to unlocked and the
 * dialog becomes the supporter view. The email is never kept.
 */
export function SupporterActivate() {
  const { t } = useTranslation();
  const s = useSupporter();
  const { setConfig } = useStore();
  const [email, setEmail] = useState('');
  const [check, setCheck] = useState<Check>('idle');
  if (!s.panelActivate) {
    return (
      <p className="text-center text-sm text-text-secondary">
        {t('supporter.alreadyShort')}{' '}
        <button
          type="button"
          onClick={() => setSupporterActivateOpen(true)}
          aria-expanded={false}
          className="rounded-sm font-medium text-primary underline-offset-2 hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/50"
          data-supporter-activate-link
        >
          {t('supporter.activate')}
        </button>
      </p>
    );
  }
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const value = email.trim();
    if (!value.includes('@')) {
      setCheck('invalid_email');
      return;
    }
    setCheck('checking');
    const r = await verifySupporterEmail(value);
    if (r.state === 'unlocked') {
      setEmail('');
      setCheck('idle');
      try {
        setConfig((await envkit.config()) as AppConfig);
      } catch {
        // the panel already shows the unlock
      }
      return;
    }
    if (r.state === 'invalid') setCheck(r.detail === 'email' ? 'invalid_email' : 'invalid_token');
    else setCheck(r.state);
  };
  const message: Partial<Record<Check, string>> = {
    not_found: t('supporter.notFound'),
    device_limit: t('supporter.deviceLimit'),
    offline: t('supporter.offline'),
    rate_limited: t('supporter.rateLimited'),
    unavailable: t('supporter.unavailable'),
    invalid_email: t('supporter.invalidEmail'),
    invalid_token: t('supporter.invalidToken'),
  };
  const error = message[check];
  return (
    <form onSubmit={submit} className="space-y-2 rounded-lg border border-border bg-surface/40 p-3" data-supporter-unlock noValidate>
      <div className="flex items-baseline justify-between gap-2">
        <label htmlFor="supporter-unlock-email" className="text-sm font-medium text-foreground">
          {t('supporter.activateTitle')}
        </label>
        <button
          type="button"
          onClick={() => {
            setSupporterActivateOpen(false);
            setCheck('idle');
          }}
          disabled={check === 'checking'}
          aria-expanded
          className="rounded-sm text-xs text-text-muted underline-offset-2 hover:text-foreground hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
          data-supporter-activate-cancel
        >
          {t('supporter.cancel')}
        </button>
      </div>
      <div className="flex gap-2">
        <Input
          id="supporter-unlock-email"
          type="email"
          autoFocus
          autoComplete="email"
          value={email}
          onChange={(e) => {
            setEmail(e.target.value);
            if (check !== 'checking') setCheck('idle');
          }}
          placeholder={t('supporter.emailPlaceholder')}
          className="min-w-0 flex-1"
          aria-invalid={error ? true : undefined}
          aria-describedby="supporter-unlock-status"
        />
        <Button type="submit" variant="primary" busy={check === 'checking'} disabled={!email.trim()} data-supporter-activate>
          {check === 'checking' ? t('supporter.checking') : t('supporter.activate')}
        </Button>
      </div>
      <p id="supporter-unlock-status" role="status" aria-live="polite" className="min-h-4 text-xs">
        {error ? <span className="text-danger">{error}</span> : <span className="text-text-muted">{t('supporter.emailNote')}</span>}
      </p>
    </form>
  );
}

/**
 * The theme and app icon pickers (the dialog and Settings → General share them). Locked: the same
 * tiles as a preview with a lock on each supporter extra; unlocked: radio groups that apply on click.
 */
export function SupporterPickers({ locked = false, large = false }: { locked?: boolean; large?: boolean } = {}) {
  const { t } = useTranslation();
  const s = useSupporter();
  const [error, setError] = useState<string | null>(null);
  const run = (p: Promise<unknown>) => {
    setError(null);
    p.catch((err) => setError(err instanceof Error ? err.message : String(err)));
  };
  const heading = large ? 'text-base font-semibold' : 'text-sm font-medium';
  return (
    <div className={large ? 'space-y-5' : 'space-y-4'} data-supporter-pickers={locked ? undefined : ''}>
      <div className="space-y-2.5">
        <h3 className={heading}>{t('supporter.themesHeading')}</h3>
        <ThemePicker value={s.theme} locked={locked} onPick={(id) => run(chooseSupporterTheme(id))} />
      </div>
      <div className="space-y-2.5">
        <h3 className={heading}>{t('supporter.iconsHeading')}</h3>
        <AppIconPicker value={s.icon} locked={locked} onPick={(id) => run(chooseSupporterIcon(id))} />
      </div>
      {error && (
        <p role="alert" className="text-xs text-danger">
          {error}
        </p>
      )}
    </div>
  );
}

function useOnline(): boolean {
  const [online, setOnline] = useState(() => (typeof navigator === 'undefined' ? true : navigator.onLine !== false));
  useEffect(() => {
    const update = () => setOnline(navigator.onLine !== false);
    window.addEventListener('online', update);
    window.addEventListener('offline', update);
    return () => {
      window.removeEventListener('online', update);
      window.removeEventListener('offline', update);
    };
  }, []);
  return online;
}

/**
 * The live goal: "$X of $Y goal" (or "this month" only when the backend says the total is monthly,
 * period "month") and a bar. Hidden when it can't load or offline.
 */
function GoalBar({ quiet = false }: { quiet?: boolean }) {
  const { t, i18n } = useTranslation();
  const support = useSupportConfig();
  const online = useOnline();
  const goal = supportGoalView(support, online, i18n?.language ?? 'en');
  if (!goal) return null;
  const pct = Math.round(goal.fraction * 100);
  const text = t(goal.monthly ? 'supporter.goalMonth' : 'supporter.goalTotal', { raised: goal.raised, goal: goal.goal });
  return (
    <div className={cn('space-y-2', !quiet && 'rounded-lg border border-border bg-surface/40 px-4 py-3')} data-support-goal>
      <p className={cn('tabular-nums', quiet ? 'text-xs text-text-muted' : 'text-sm text-text-secondary')}>{text}</p>
      <div
        role="progressbar"
        aria-label={text}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={pct}
        className="h-1.5 overflow-hidden rounded-full bg-muted"
      >
        <div className="h-full rounded-full bg-primary" style={{ width: `${pct}%` }} />
      </div>
    </div>
  );
}

const STRIP = SUPPORTER_THEMES.filter((id) => id !== 'default');

/**
 * The locked supporter themes as a strip of small windows; a click previews one below (light and
 * dark, with its terminal), a second click on the same tile folds it away. Drawn, never applied.
 */
function ThemeStrip() {
  const { t } = useTranslation();
  const { theme: mode } = useTheme();
  const dark = mode === 'dark';
  const [preview, setPreview] = useState<SupporterThemeId | null>(null);
  return (
    <div className="space-y-2.5" data-supporter-strip>
      <div className="flex items-baseline justify-between gap-2">
        <h3 className="text-sm font-medium text-foreground">{t('supporter.stripTitle')}</h3>
        <span className="text-xs text-text-muted">{t('supporter.previewHint')}</span>
      </div>
      <div role="group" aria-label={t('supporter.stripTitle')} className="grid grid-cols-3 gap-2 sm:grid-cols-6">
        {STRIP.map((id) => {
          const name = t(`supporter.theme.${id}`);
          const on = preview === id;
          return (
            <button
              key={id}
              type="button"
              aria-pressed={on}
              aria-controls="supporter-strip-preview"
              aria-label={`${name} (${t('supporter.locked')})`}
              data-supporter-theme-preview={id}
              onClick={() => setPreview(on ? null : id)}
              className="group rounded-lg p-0.5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
            >
              <span
                className={cn(
                  'block aspect-[160/100] overflow-hidden rounded-md border border-border transition-[box-shadow,border-color] duration-150',
                  on ? 'ring-2 ring-primary ring-offset-2 ring-offset-background' : 'group-hover:border-text-muted',
                )}
              >
                <ThemeWindow id={id} s={THEME_SWATCHES[id][dark ? 'dark' : 'light']} dark={dark} className="h-full w-full" />
              </span>
              <span className={cn('mt-1 block truncate text-center text-2xs', on ? 'font-medium text-foreground' : 'text-text-secondary')}>{name}</span>
            </button>
          );
        })}
      </div>
      <div id="supporter-strip-preview">{preview && <ThemePreview id={preview} unlockNote={false} />}</div>
    </div>
  );
}

/**
 * The dialog the support heart opens (openSupporterPanel). ONE screen that adapts:
 * - Not a supporter: heart, "Help keep EnvKit going", one line on what EnvKit costs (time, AI
 *   tools), the live goal, ONE big "Support on Ko-fi", a strip of the supporter themes (a click
 *   previews one), "Already supported? Activate" which opens the Ko-fi email IN PLACE (errors
 *   inline), then Discord and the "stays free" footer.
 * - Supporter: a small "You're a supporter, thank you" header with the heart badge, the theme and
 *   icon pickers front and centre, and below, quieter, the goal and "Support again on Ko-fi" (a
 *   supporter may give again, monthly). Never asks for the email again.
 */
export function SupporterPanel() {
  const { t } = useTranslation();
  const s = useSupporter();
  const support = useSupportConfig();
  const koFi = () => void envkit.shell.openExternal(support.url || KOFI_URL);
  const body = s.unlocked ? (
    <div className="space-y-6" data-supporter-panel data-supporter-unlocked>
      <div className="flex items-center gap-3">
        <span aria-hidden className="flex size-10 shrink-0 items-center justify-center rounded-full bg-primary/12 text-primary" data-supporter-status>
          <Icon name="heart" size={18} />
        </span>
        <div className="min-w-0">
          <h2 className="text-base font-semibold text-balance">{t('supporter.thanksTitle')}</h2>
          <p className="text-sm text-text-secondary">{t('supporter.thanksBody')}</p>
        </div>
      </div>
      <SupporterPickers large />
      <div className="space-y-3 border-t border-border pt-4" data-supporter-again>
        <p className="text-sm text-text-secondary">{t('supporter.againBody')}</p>
        <GoalBar quiet />
        <Button variant="ghost" onClick={koFi} data-support-kofi-again>
          <Icon name="heart" size={14} />
          {t('supporter.koFiAgain')}
          <Icon name="external" size={12} />
        </Button>
      </div>
    </div>
  ) : (
    <div className="space-y-5" data-supporter-panel>
      <div className="flex flex-col items-center gap-3 pt-1 text-center">
        <span aria-hidden className="flex size-12 items-center justify-center rounded-full bg-primary/10 text-primary">
          <Icon name="heart" size={22} />
        </span>
        <h2 className="text-lg font-semibold tracking-tight text-balance">{t('supporter.askTitle')}</h2>
        <p className="max-w-[48ch] text-sm leading-relaxed text-text-secondary">{t('supporter.askBody')}</p>
      </div>
      <GoalBar />
      <Button variant="primary" onClick={koFi} className="h-10 w-full text-sm" data-support-kofi>
        {t('supporter.koFi')}
        <Icon name="external" size={14} />
      </Button>
      <div className="space-y-4 border-t border-border pt-4">
        <ThemeStrip />
        <SupporterActivate />
      </div>
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 border-t border-border pt-4">
        <p className="text-xs text-text-muted">{t('supporter.optional')}</p>
        <Button variant="link" className="text-xs" onClick={() => void envkit.shell.openExternal(ENVKIT_DISCORD_URL)} data-support-discord>
          {t('supporter.discordLink')}
        </Button>
      </div>
    </div>
  );
  return (
    <Modal open={s.panelOpen} onClose={closeSupporterPanel} title={t('supporter.title')} className="max-w-[540px]" guardChanges={false} focusPanel>
      {body}
    </Modal>
  );
}

/**
 * Mount ONCE in the app layout: loads the unlock state from the config, paints the stored theme,
 * shows the stored app icon in shells that don't apply it at launch, and hosts the panel.
 */
export function SupporterRuntime() {
  const { config } = useStore();
  const general = (config?.general ?? null) as Record<string, unknown> | null;
  const token = general?.supporter_token;
  const theme = general?.supporter_theme;
  const icon = general?.app_icon;
  useEffect(() => {
    if (!general) return;
    let alive = true;
    void loadSupporter(general).then((st) => {
      if (!alive) return;
      applySupporterTheme(st.theme);
      if (st.icon !== 'default') void envkit.app.setIcon(st.icon).catch(() => {});
    });
    return () => {
      alive = false;
    };
    // Re-run only when a supporter key changes, not on every config refresh.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [general !== null, token, theme, icon]);
  return <SupporterPanel />;
}
