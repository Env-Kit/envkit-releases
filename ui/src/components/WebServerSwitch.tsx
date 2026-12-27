import { prettifyError } from '@/lib/pretty-error';
import { portConflict, switchFailure } from '@/lib/port-conflict';
import { errorToastIsReported } from '@shared/environment-errors';
import { errorWasReported } from '@/lib/reported-errors';
import { Hint, NewDot, Spinner, StatusDot, Toggle, buttonClass } from '@/components/ui/primitives';
import { memo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Link } from 'react-router-dom';
import { cn } from '@/lib/utils';
import { envkit } from '@/lib/envkit';
import { bundledById, runtimeStatus, useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { ServiceLogo } from '@/components/ServiceLogo';
import { Icon } from '@/components/Icon';
import { useTooltip } from '@/components/ui/Tooltip';
import { pillLabelClasses } from '@/lib/web-server-pill';
import { webServerOffered } from '@/lib/web-server-offer';
import { useSeenFeature } from '@/lib/seen-feature';
import type { ExtraWebServer, Status } from '@/lib/types';

type WebServer = 'nginx' | 'apache' | 'caddy' | 'frankenphp';
/** `about`: the i18n key of the line under the name. */
const ALL_OPTIONS: { id: WebServer; label: string; about: string }[] = [
  { id: 'nginx', label: 'Nginx', about: 'settings.webServer.aboutNginx' },
  { id: 'apache', label: 'Apache', about: envkit.platform === 'win32' ? 'settings.webServer.aboutApache' : 'settings.webServer.aboutApacheUnix' },
  { id: 'caddy', label: 'Caddy', about: 'settings.webServer.aboutCaddy' },
  { id: 'frankenphp', label: 'FrankenPHP', about: 'settings.webServer.aboutFrankenphp' },
];
// Apache: Windows, and macOS in the new app (its own httpd build); classic on macOS has none,
// and offering it there would be a dead end (lib/web-server-offer.ts decides).
const OPTIONS = ALL_OPTIONS.filter((o) => webServerOffered(o.id, envkit.platform as NodeJS.Platform));

/**
 * Web-server selector (nginx, apache or caddy). One is the active server (on :80/:443),
 * so picking one calls setWebServer, which stops the previous server, applies config,
 * and starts the chosen one if the old one was running. Each card surfaces the live
 * runtime state so the choice and its effect are obvious. Below the cards, another
 * installed server can also run on its own ports (#234).
 */
export const WebServerSwitch = memo(function WebServerSwitch({
  variant = 'cards',
  className,
}: {
  variant?: 'cards' | 'pill';
  className?: string;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const { config, status, refresh, holdStatus } = useStore();
  const raw = config?.general?.web_server as WebServer | undefined;
  const active: WebServer = raw && ALL_OPTIONS.some((o) => o.id === raw) ? raw : 'nginx';
  const [busy, setBusy] = useState<WebServer | null>(null);

  // Only INSTALLED servers are offered (plus the active one, so the control never
  // shows an empty selection). A server that isn't installed can't be started by
  // picking it, and listing it as "Not installed" only made the switcher noisy —
  // installing happens on the Services page. With a single option there is
  // nothing to switch to: the pill collapses to a plain chip and the cards get a
  // pointer to Services instead of a disabled grid.
  const isRtl = typeof document !== 'undefined' && document.documentElement.dir === 'rtl';
  const VISIBLE = OPTIONS.filter((o) => o.id === active || bundledById(status, o.id)?.installed);
  const canSwitch = VISIBLE.length >= 2;
  const lockHint = canSwitch ? undefined : t('settings.webServer.installMore');

  /** The switch's own refusals in the window's language; what the server printed stays as is. */
  const switchErrorText = (raw: string): string | null => {
    const f = switchFailure(raw);
    if (!f) return null;
    if (f.kind === 'didntStart') {
      const held = portConflict(raw);
      const reason = held ? t(`serviceDetail.portHeld.${held.holder ? 'app' : held.system ? 'system' : 'unknown'}`, { app: held.holder, port: held.port }) : f.reason;
      return t('settings.webServer.switchHeld', { server: f.server, previous: f.previous, reason });
    }
    if (f.kind === 'refused') {
      const text = t('settings.webServer.switchRefused', { server: f.server, previous: f.previous, reason: f.reason });
      return f.vhost ? `${text}\n${t('settings.webServer.switchVhost', f.vhost)}` : text;
    }
    return t(f.kind === 'clash' ? 'settings.webServer.switchClash' : 'settings.webServer.switchStranded', { ...f });
  };

  const select = async (ws: WebServer) => {
    if (ws === active || busy || !canSwitch) return;
    setBusy(ws);
    try {
      await holdStatus(() => envkit.setWebServer(ws));
      await refresh();
    } catch (err) {
      const raw = err instanceof Error ? err.message : String(err);
      toast.error(switchErrorText(raw) ?? prettifyError(err), { reported: errorWasReported(err) && errorToastIsReported(raw) });
      // The previous server was stopped and started again: show what runs now.
      await refresh().catch(() => {});
    } finally {
      setBusy(null);
    }
  };

  // Compact pill (Dashboard header) — a sliding segmented control. With only one
  // option (macOS, no Apache build) there's nothing to segment between, so show
  // a plain confident "active" chip instead of a half-width slider over a single
  // button — the segmented-control look only makes sense with 2+ choices.
  if (variant === 'pill') {
    if (!canSwitch) {
      const only = VISIBLE[0] ?? OPTIONS[0];
      return (
        <span
          title={lockHint}
          className={cn(
            'inline-flex items-center gap-1.5 rounded-full border border-primary/40 bg-primary/10 px-3 py-1 text-xs font-medium text-primary',
            className,
          )}
        >
          <ServiceLogo id={only.id} size={16} title={only.label} />
          {only.label}
        </span>
      );
    }

    const fit = pillLabelClasses(VISIBLE.map((o) => o.id));
    const activeLabel = (VISIBLE.find((o) => o.id === active) ?? VISIBLE[0]).label;
    return (
      // The wrapper is the size container the labels query (lib/web-server-pill.ts):
      // when it is too narrow for every labelled segment, the segments fall back to
      // brand marks and the active server's name is shown as text beside the pill.
      <div className={cn('@container/ws flex w-full min-w-0 flex-wrap items-center gap-x-2 gap-y-1', className)}>
        <div
          role="radiogroup"
          aria-label={t('settings.sections.webServer')}
          // Equal-width segments (auto-cols-fr): the sliding highlight is positioned as
          // index × 100% of one segment, which only lines up when every segment is the
          // same width — 'FrankenPHP' is twice as wide as 'Nginx' otherwise.
          className="relative inline-grid shrink-0 grid-flow-col auto-cols-fr rounded-full border border-border bg-surface/50 p-0.5"
        >
          <span
            aria-hidden
            className="absolute inset-y-0.5 start-0.5 rounded-full bg-primary shadow-sm transition-transform duration-200 ease-out"
            style={{
              // Inset by the container padding on both sides, then one segment wide;
              // slide by whole segments, mirrored in RTL (grid columns flow right-to-left).
              width: `calc((100% - 0.25rem) / ${VISIBLE.length})`,
              transform: `translateX(${(isRtl ? -1 : 1) * Math.max(0, VISIBLE.findIndex((o) => o.id === active)) * 100}%)`,
            }}
          />
          {VISIBLE.map((opt) => (
            <PillSegment
              key={opt.id}
              id={opt.id}
              label={opt.label}
              labelClass={fit.label}
              active={active === opt.id}
              busy={busy === opt.id}
              disabled={busy !== null}
              onSelect={() => void select(opt.id)}
            />
          ))}
        </div>
        <span aria-hidden dir="ltr" className={cn('shrink-0 text-xs font-medium text-foreground', fit.activeName)}>
          {activeLabel}
        </span>
      </div>
    );
  }

  return (
    <div className={cn('flex flex-col gap-3', className)}>
    <div
      role="radiogroup"
      aria-label={t('settings.sections.webServer')}
      className={cn(
        VISIBLE.length >= 4
          ? 'grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-4'
          : VISIBLE.length === 3
            ? 'grid grid-cols-1 gap-3 sm:grid-cols-3'
            : VISIBLE.length === 2
              ? 'grid grid-cols-2 gap-3'
              : 'grid grid-cols-1 gap-3 sm:max-w-xs',
      )}
    >
      {VISIBLE.map((opt) => {
        const isActive = active === opt.id;
        const installed = bundledById(status, opt.id)?.installed ?? false;
        const running = runtimeStatus(status, opt.id).state === 'running';
        const isBusy = busy === opt.id;
        const state = running ? 'running' : installed ? 'installed' : 'missing';
        const stateLabel =
          state === 'running'
            ? t('settings.webServer.stateRunning')
            : state === 'installed'
              ? t('settings.webServer.stateReady')
              : t('settings.webServer.stateNotInstalled');

        return (
          <button
            key={opt.id}
            role="radio"
            aria-checked={isActive}
            disabled={busy !== null || !canSwitch}
            onClick={() => void select(opt.id)}
            className={cn(
              'group relative flex flex-col gap-3 rounded-xl border p-4 text-start transition-all',
              'disabled:cursor-default',
              isActive
                ? 'border-primary bg-primary/5 ring-1 ring-primary/40 shadow-sm'
                : 'border-border bg-surface/40 hover:border-primary/40 hover:bg-surface/70',
            )}
          >
            <div className="flex items-center justify-between">
              <span
                className={cn(
                  'flex h-11 w-11 items-center justify-center rounded-xl transition-colors',
                  isActive
                    ? 'bg-surface-raised ring-1 ring-primary/30'
                    : 'bg-surface group-hover:bg-surface-raised',
                )}
              >
                <ServiceLogo id={opt.id} size={28} title={opt.label} />
              </span>

              {/* selected check / busy spinner */}
              {isBusy ? (
                <Spinner className="size-4 text-primary" />
              ) : isActive ? (
                <span className="flex h-5 w-5 items-center justify-center rounded-full bg-primary text-primary-foreground">
                  <Icon name="check" size={12} />
                </span>
              ) : null}
            </div>

            <div className="flex flex-col gap-0.5">
              <span className="text-sm font-semibold text-foreground">{opt.label}</span>
              <span className="text-xs text-text-muted">{t(opt.about)}</span>
            </div>

            <div className="flex items-center gap-1.5">
              <StatusDot state={state === 'running' ? 'running' : state === 'installed' ? 'ready' : 'notSetUp'} size="xs" />
              <span className="text-2xs font-medium text-text-secondary">
                {isActive ? t('settings.webServer.activeState', { state: stateLabel }) : stateLabel}
              </span>
            </div>
          </button>
        );
      })}
    </div>
    <ExtraWebServers
      active={active}
      options={VISIBLE.filter((o) => o.id !== active && bundledById(status, o.id)?.installed)}
      extras={(status as Status | null | undefined)?.extraWebServers ?? []}
      disabled={busy !== null}
      refresh={refresh}
    />
    {!canSwitch && (
      <p className="text-xs text-text-muted">
        {lockHint}{' '}
        <Link to="/services" className={buttonClass('link', 'sm', 'inline')}>
          {t('nav.services')}
        </Link>
      </p>
    )}
    </div>
  );
});

/** One segment of the pill: the brand mark, plus the label when the pill has room. */
function PillSegment({
  id,
  label,
  labelClass,
  active,
  busy,
  disabled,
  onSelect,
}: {
  id: WebServer;
  label: string;
  labelClass: string;
  active: boolean;
  busy: boolean;
  disabled: boolean;
  onSelect: () => void;
}) {
  const { triggerProps: tip, tooltip } = useTooltip(label);
  return (
    <>
      <button
        type="button"
        role="radio"
        aria-checked={active}
        aria-label={label}
        aria-busy={busy || undefined}
        disabled={disabled}
        onClick={onSelect}
        {...tip}
        className={cn(
          'relative z-10 inline-flex items-center justify-center gap-1.5 whitespace-nowrap rounded-full px-1.5 py-1 text-center text-xs font-medium transition-colors disabled:cursor-default',
          'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
          active ? 'text-primary-foreground' : 'text-text-secondary hover:text-foreground',
        )}
      >
        {/* Brand marks are green-family; on the mint active pill they sit in a surface disc.
            Inert: the button carries the name, and the logo's native title would
            double up with the tooltip. */}
        <span
          aria-hidden
          className={cn(
            'pointer-events-none inline-flex size-5 shrink-0 items-center justify-center rounded-full transition-colors',
            active && 'bg-surface',
            busy && 'motion-safe:animate-pulse',
          )}
        >
          <ServiceLogo id={id} size={14} />
        </span>
        <span className={labelClass}>
          <span className="pe-1.5">{busy ? '…' : label}</span>
        </span>
      </button>
      {tooltip}
    </>
  );
}

/**
 * #234: the installed web servers that aren't the active one, each with "Also run on its own
 * ports". One that is on serves every site too, with the same .test certificates, on its own
 * HTTP/HTTPS pair (the engine gives it one when its ports are taken: Apache 8080/8443, …).
 */
function ExtraWebServers({
  active,
  options,
  extras,
  disabled,
  refresh,
}: {
  active: WebServer;
  options: { id: WebServer; label: string }[];
  extras: ExtraWebServer[];
  disabled: boolean;
  refresh: () => Promise<unknown> | void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const { seen, markSeen } = useSeenFeature('feat-webserver-extra');
  const [busy, setBusy] = useState<WebServer | null>(null);
  const set = envkit.setExtraWebServer;
  if (!set || options.length === 0) return null;
  const activeLabel = ALL_OPTIONS.find((o) => o.id === active)?.label ?? active;

  const toggle = async (id: WebServer, label: string, on: boolean) => {
    markSeen();
    setBusy(id);
    try {
      const r = await set(id, on);
      toast.success(
        on ? t('settings.webServer.extraOn', { name: label, http: r.http, https: r.https }) : t('settings.webServer.extraOff', { name: label, active: activeLabel }),
      );
    } catch (err) {
      toast.error(prettifyError(err));
    } finally {
      setBusy(null);
      await refresh();
    }
  };

  return (
    <div className="flex flex-col gap-2 rounded-xl border border-border bg-surface/40 p-4">
      <div className="flex items-center gap-2">
        <span className="text-sm font-semibold text-foreground">{t('settings.webServer.extraTitle')}</span>
        {!seen && <NewDot title={t('nav.newFeature')} />}
      </div>
      <Hint>{t('settings.webServer.extraHint')}</Hint>
      <ul className="flex flex-col divide-y divide-border/60">
        {options.map((o) => {
          const on = extras.find((e) => e.id === o.id);
          return (
            <li key={o.id} className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 py-2 first:pt-1 last:pb-0">
              <span className="flex min-w-0 items-center gap-2">
                <ServiceLogo id={o.id} size={18} title={o.label} />
                <Toggle
                  label={t('settings.webServer.extraToggle', { name: o.label })}
                  checked={Boolean(on)}
                  disabled={disabled || busy !== null}
                  onChange={(next) => void toggle(o.id, o.label, next)}
                />
                {busy === o.id && <Spinner className="size-3.5 text-primary" />}
              </span>
              {on && (
                <span dir="ltr" className="font-mono text-xs text-text-secondary">
                  {t('settings.webServer.extraPorts', { http: on.http, https: on.https })}
                </span>
              )}
            </li>
          );
        })}
      </ul>
    </div>
  );
}
