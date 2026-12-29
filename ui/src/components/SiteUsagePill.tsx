/**
 * Site Sleep on the Sites page and the site header:
 *
 * - `SiteUsagePill` — on every awake site: "⚡ 1.1 GB · 0.8% CPU" when its
 *   background processes use memory, "2 background processes" when they run
 *   but couldn't be measured, "No background processes" otherwise (such a site
 *   can still sleep; only its wake page changes). Hover or keyboard focus opens a small non-modal
 *   popover (portal + fixed, so the card's `overflow-hidden` can't clip it)
 *   with a row per process group, the last visit, the shared-PHP note and
 *   "Put to sleep".
 * - `SiteAsleepControls` — the "Asleep · 3 days" badge + Wake button that
 *   replaces the pill on an asleep site (card and site header).
 * - `SiteAwakeUntil` — "Awake until 15:40" + Keep awake on a site woken for an
 *   hour (it goes back to sleep then).
 *
 * The popover is a dialog, not role="tooltip", because it holds a button; it
 * stays open while the pointer or focus is inside the pill or the panel.
 */
import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type FocusEvent,
  type KeyboardEvent as ReactKeyboardEvent,
} from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Button, NewDot, StatusPill } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { computeMenuPosition, type MenuPosition } from '@/lib/menu-position';
import { durationSince, formatBytes, formatCpu, relativeFrom, usagePillState, usageTone } from '@/lib/site-usage';
import { useSeenFeature } from '@/lib/seen-feature';
import { sleepFocus } from '@/lib/sleep-focus';
import { useStore } from '@/lib/store';
import { cn } from '@/lib/utils';
import type { SleepBlocker } from '@shared/site-sleep-rules';
import type { SiteUsageReport, UsageGroup } from '@shared/site-usage-types';

const PANEL_WIDTH = 288;
/** Hover intent: a short open delay ignores a pointer passing over; the close delay lets it cross the gap into the panel. */
const OPEN_DELAY_MS = 120;
const CLOSE_DELAY_MS = 180;

/** Amber text: the `--warning` token clears 4.5:1 on its own /10 tint in both themes. */
const HIGH_TONE = 'border-warning/40 bg-warning/10 text-warning';
const NORMAL_TONE = 'border-border bg-surface/40 text-text-secondary';

const TABBABLE = 'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

/** The next tabbable element after `el` in document order (the panel is portalled, so the browser's own order skips it). */
function nextTabbableAfter(el: HTMLElement, skip: HTMLElement | null): HTMLElement | null {
  const all = [...document.querySelectorAll<HTMLElement>(TABBABLE)].filter(
    (n) => !skip?.contains(n) && n.offsetParent !== null,
  );
  const i = all.indexOf(el);
  return i >= 0 ? (all[i + 1] ?? null) : null;
}

function useGroupLabel() {
  const { t } = useTranslation();
  return useCallback(
    (g: UsageGroup, queueGroups: number): string => {
      switch (g.kind) {
        case 'horizon':
          return g.processes === 1
            ? t('sites.sleep.horizonOne')
            : t('sites.sleep.horizon', { count: g.processes });
        case 'queue':
          // Several named workers would read as identical rows; keep their names.
          return queueGroups > 1 && g.label ? `${t('sites.sleep.queue')} · ${g.label}` : t('sites.sleep.queue');
        case 'scheduler':
          return t('sites.sleep.scheduler');
        case 'reverb':
          return t('sites.sleep.reverb');
        case 'octane':
          return t('sites.sleep.octane');
        case 'dev':
          return t('sites.sleep.dev');
        default:
          return g.label;
      }
    },
    [t],
  );
}

export function SiteUsagePill({
  siteName,
  usage,
  sleepBlocked,
  nginxExtra,
  onChanged,
  className,
  now,
}: {
  siteName: string;
  usage: SiteUsageReport;
  /**
   * Why "Put to sleep" can't run (shared sleepBlocker), or null when it can.
   * A blocked site still gets the button, disabled, with the reason beside it.
   */
  sleepBlocked: SleepBlocker | null;
  /** The site has custom nginx directives (they're paused while asleep). */
  nginxExtra: boolean;
  /** Called after a successful sleep so the page re-reads usage. */
  onChanged?: () => void;
  className?: string;
  /** The page's minute clock (useMinuteNow), so "last opened" stays current. */
  now?: Date;
}) {
  const { t, i18n } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const groupLabel = useGroupLabel();
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<MenuPosition | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const timer = useRef<number | null>(null);
  // Esc hands focus back to the pill; that focus must not reopen the panel.
  const suppressFocusOpen = useRef(false);
  const panelId = useId();
  const titleId = useId();

  const clearTimer = () => {
    if (timer.current !== null) {
      window.clearTimeout(timer.current);
      timer.current = null;
    }
  };
  const openSoon = () => {
    clearTimer();
    timer.current = window.setTimeout(() => setOpen(true), OPEN_DELAY_MS);
  };
  const closeSoon = () => {
    clearTimer();
    timer.current = window.setTimeout(() => {
      // A pointer leaving must not close it while keyboard focus is still on
      // the pill or inside the panel (WCAG 1.4.13: content stays until dismissed).
      const active = document.activeElement;
      if (active && (triggerRef.current?.contains(active) || panelRef.current?.contains(active))) return;
      setOpen(false);
    }, CLOSE_DELAY_MS);
  };
  useEffect(() => clearTimer, []);

  // Just woken by the user's own Wake: take focus (without popping the panel).
  useEffect(() => {
    if (!sleepFocus.consume(siteName, 'awake')) return;
    suppressFocusOpen.current = true;
    triggerRef.current?.focus();
  }, [siteName]);

  const rtl = typeof document !== 'undefined' && document.documentElement.dir === 'rtl';

  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    const trigger = triggerRef.current;
    const panel = panelRef.current;
    if (!trigger || !panel) return;
    setPos(
      computeMenuPosition({
        anchorRect: trigger.getBoundingClientRect(),
        menuSize: { width: panel.offsetWidth || PANEL_WIDTH, height: panel.offsetHeight },
        viewport: { width: window.innerWidth, height: window.innerHeight },
        // computeMenuPosition aligns to the trigger's END edge; the pill sits at
        // the card's start, so ask for the opposite direction to align the
        // panel's START edge with the pill (left in LTR, right in RTL).
        dir: rtl ? 'ltr' : 'rtl',
      }),
    );
  }, [open, rtl]);

  useEffect(() => {
    if (!open) return;
    const close = () => setOpen(false);
    // Capture phase + stopImmediatePropagation: this Esc closes the popover
    // only, never a dialog or page handler listening further along.
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      e.stopImmediatePropagation();
      const inside = panelRef.current?.contains(document.activeElement);
      close();
      if (inside) {
        suppressFocusOpen.current = true;
        triggerRef.current?.focus();
      }
    };
    const onPointerDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (panelRef.current?.contains(target) || triggerRef.current?.contains(target)) return;
      close();
    };
    const onScroll = (e: Event) => {
      if (panelRef.current?.contains(e.target as Node)) return;
      close();
    };
    document.addEventListener('keydown', onKey, true);
    document.addEventListener('mousedown', onPointerDown);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', close);
    return () => {
      document.removeEventListener('keydown', onKey, true);
      document.removeEventListener('mousedown', onPointerDown);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', close);
    };
  }, [open]);

  // The panel is portalled to <body>, so Tab order would skip it: route Tab
  // from the pill into the panel, Shift+Tab from its first control back to the
  // pill, and Tab off its last control on to whatever follows the pill.
  const onTriggerKeyDown = (e: ReactKeyboardEvent) => {
    if (e.key !== 'Tab' || e.shiftKey || !open) return;
    const first = panelRef.current?.querySelector<HTMLElement>(TABBABLE);
    if (!first) return;
    e.preventDefault();
    first.focus();
  };
  const onPanelKeyDown = (e: ReactKeyboardEvent) => {
    if (e.key !== 'Tab') return;
    const items = [...(panelRef.current?.querySelectorAll<HTMLElement>(TABBABLE) ?? [])];
    if (items.length === 0) return;
    const trigger = triggerRef.current;
    if (e.shiftKey && document.activeElement === items[0]) {
      e.preventDefault();
      trigger?.focus();
    } else if (!e.shiftKey && document.activeElement === items[items.length - 1] && trigger) {
      e.preventDefault();
      const next = nextTabbableAfter(trigger, panelRef.current);
      setOpen(false);
      next?.focus();
    }
  };

  /** Keep it open while focus moves between the pill and the panel. */
  const onBlurOut = (e: FocusEvent) => {
    const next = e.relatedTarget as Node | null;
    if (next && (panelRef.current?.contains(next) || triggerRef.current?.contains(next))) return;
    closeSoon();
  };

  const tone = usageTone(usage.rssBytes);
  const size = formatBytes(usage.rssBytes);
  const cpu = formatCpu(usage.cpuPercent);
  const queueGroups = usage.groups.filter((g) => g.kind === 'queue').length;
  const lastVisit = usage.lastVisit ? relativeFrom(usage.lastVisit, now ?? new Date(), i18n.language || 'en') : null;
  const sleepKey = `sleep-${siteName}`;
  const state = usagePillState(usage);
  // Without a memory reading the pill names what runs (or that nothing does).
  const summary =
    state === 'idle' ? t('sites.sleep.noProcesses') : t('sites.sleep.processesRunning', { count: usage.running });
  const pillLabel =
    state === 'measured' ? t('sites.sleep.pillLabel', { size, cpu }) : t('sites.sleep.pillLabelPlain', { summary });
  const blockedReason =
    sleepBlocked === 'custom-vhost'
      ? t('sites.sleep.unavailableCustomVhost')
      : sleepBlocked === 'disabled'
        ? t('sites.sleep.unavailableDisabled')
        : null;
  const blockedId = useId();

  const style: CSSProperties = pos
    ? {
        top: pos.top,
        left: pos.left,
        width: PANEL_WIDTH,
        maxHeight: pos.maxHeight,
        overflowY: pos.maxHeight !== undefined ? 'auto' : undefined,
        transformOrigin: `${rtl ? 'right' : 'left'} ${pos.placement === 'above' ? 'bottom' : 'top'}`,
      }
    : { top: 0, left: 0, width: PANEL_WIDTH, visibility: 'hidden' };

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={open ? panelId : undefined}
        aria-label={pillLabel}
        onPointerEnter={openSoon}
        onPointerLeave={closeSoon}
        onFocus={() => {
          clearTimer();
          if (suppressFocusOpen.current) {
            suppressFocusOpen.current = false;
            return;
          }
          setOpen(true);
        }}
        onBlur={onBlurOut}
        onKeyDown={onTriggerKeyDown}
        onClick={() => {
          clearTimer();
          setOpen(true);
        }}
        className={cn(
          // A small button's shape: it opens something, so it isn't a status pill.
          'inline-flex h-8 max-w-full min-w-0 items-center gap-1.5 rounded-md border px-2.5 text-xs font-medium transition-colors',
          'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
          tone === 'high' ? HIGH_TONE : cn(NORMAL_TONE, 'hover:text-foreground'),
          className,
        )}
      >
        {state === 'measured' ? (
          <>
            <Icon name="lightning" size={12} className="shrink-0" />
            <span className="truncate font-mono" dir="ltr">
              {size} · {t('sites.sleep.cpu', { value: cpu })}
            </span>
          </>
        ) : (
          <>
            <Icon name={state === 'idle' ? 'moon' : 'lightning'} size={12} className="shrink-0" />
            <span className="truncate">{summary}</span>
          </>
        )}
      </button>
      {open &&
        createPortal(
          <div
            ref={panelRef}
            id={panelId}
            role="dialog"
            aria-modal="false"
            aria-labelledby={titleId}
            style={style}
            onPointerEnter={clearTimer}
            onPointerLeave={closeSoon}
            onBlur={onBlurOut}
            onKeyDown={onPanelKeyDown}
            className="fixed z-[var(--z-tooltip)] flex flex-col gap-2.5 rounded-xl border border-border bg-surface-raised p-3 text-start shadow-2xl shadow-black/40 ring-1 ring-black/5 animate-in fade-in zoom-in-95 duration-150"
          >
            <div className="flex items-baseline justify-between gap-3">
              <h3 id={titleId} className="text-xs font-semibold text-foreground">
                {t('sites.sleep.title')}
              </h3>
              {state === 'measured' && (
                <span className="shrink-0 font-mono text-xs text-text-secondary" dir="ltr">
                  {size} · {cpu}
                </span>
              )}
            </div>
            {state === 'idle' && <p className="text-xs text-text-secondary">{t('sites.sleep.noProcessesDetail')}</p>}
            {state === 'unmeasured' && <p className="text-xs text-text-secondary">{summary}</p>}
            {usage.groups.length > 0 && (
              <ul className="flex flex-col gap-1">
                {usage.groups.map((g) => (
                  <li key={`${g.kind}:${g.label}`} className="flex items-baseline justify-between gap-3 text-xs">
                    <span className="min-w-0 truncate text-text-secondary">{groupLabel(g, queueGroups)}</span>
                    <span className="shrink-0 font-mono text-foreground" dir="ltr">
                      {formatBytes(g.rssBytes)}
                    </span>
                  </li>
                ))}
              </ul>
            )}
            {lastVisit && (
              <p className="text-xs text-text-secondary">{t('sites.sleep.lastVisit', { when: lastVisit })}</p>
            )}
            <p className="text-xs text-text-muted">{t('sites.sleep.sharedPhpNote')}</p>
            <div className="flex flex-col gap-1.5 border-t border-border pt-2.5">
              {blockedReason ? (
                <p id={blockedId} className="text-xs text-text-muted">
                  {blockedReason}
                </p>
              ) : (
                nginxExtra && <p className="text-xs text-text-muted">{t('sites.sleep.nginxNote')}</p>
              )}
              <Button
                size="sm"
                className="self-start"
                disabled={blockedReason !== null}
                aria-describedby={blockedReason ? blockedId : undefined}
                title={blockedReason ?? undefined}
                busy={isBusy(sleepKey)}
                onClick={() => {
                  void runAction({
                    key: sleepKey,
                    label: t('sites.sleep.putToSleep'),
                    startToast: false,
                    successMessage: t('sites.sleep.sleptToast', { name: siteName }),
                    run: async () => {
                      // The panel (and this button) unmount once the site is
                      // asleep: hand focus to the card's Wake button.
                      sleepFocus.request(siteName, 'wake');
                      try {
                        await envkit.sitesActions.sleep(siteName);
                      } catch (err) {
                        sleepFocus.cancel(siteName);
                        throw err;
                      }
                      sleepFocus.touch(siteName, 'wake');
                      setOpen(false);
                      await refresh();
                      onChanged?.();
                    },
                  });
                }}
              >
                <Icon name="moon" size={14} />
                <span>{t('sites.sleep.putToSleep')}</span>
              </Button>
            </div>
          </div>,
          document.body,
        )}
    </>
  );
}

/** Busy key of a site's wake. Its page reads the site again while it runs. */
export const siteWakeKey = (siteName: string) => `wake-${siteName}`;

/** "Asleep · 3 days" + Wake. Used on the site card and the site header. */
export function SiteAsleepControls({
  siteName,
  asleepSince,
  onChanged,
  className,
  now,
}: {
  siteName: string;
  asleepSince?: string;
  /** Called after a successful wake (re-read usage / the site detail). */
  onChanged?: () => void;
  className?: string;
  /** The page's minute clock (useMinuteNow), so "Asleep · 3 days" stays current. */
  now?: Date;
}) {
  const { t, i18n } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const duration = asleepSince ? durationSince(asleepSince, now ?? new Date(), i18n.language || 'en') : null;
  const wakeKey = siteWakeKey(siteName);
  const wakeRef = useRef<HTMLButtonElement>(null);
  // Just put to sleep by the user: the control they pressed is gone, so focus Wake.
  useEffect(() => {
    if (sleepFocus.consume(siteName, 'wake')) wakeRef.current?.focus();
  }, [siteName]);
  return (
    <div className={cn('flex min-w-0 items-center gap-2', className)}>
      <span title={t('sites.sleep.asleepHint')} className="flex min-w-0">
        <StatusPill state="muted" className="max-w-full">
          <span className="truncate">
            {duration ? t('sites.sleep.asleep', { duration }) : t('sites.sleep.asleepNoTime')}
          </span>
        </StatusPill>
      </span>
      <Button
        ref={wakeRef}
        size="sm"
        busy={isBusy(wakeKey)}
        onClick={() =>
          void runAction({
            key: wakeKey,
            label: t('sites.sleep.wake'),
            startToast: false,
            successMessage: t('sites.sleep.wokeToast', { name: siteName }),
            run: async () => {
              // This button unmounts once awake: the pill / title takes focus.
              sleepFocus.request(siteName, 'awake');
              try {
                await envkit.sitesActions.wake(siteName);
              } catch (err) {
                sleepFocus.cancel(siteName);
                throw err;
              }
              sleepFocus.touch(siteName, 'awake');
              await refresh();
              onChanged?.();
            },
          })
        }
      >
        {!isBusy(wakeKey) && <Icon name="sun" size={14} />}
        <span>{t('sites.sleep.wake')}</span>
      </Button>
    </div>
  );
}

/** "Awake until 15:40" + Keep awake: a site woken for an hour. Used on the site card and the site header. */
export function SiteAwakeUntil({ siteName, until, onChanged, className }: { siteName: string; until: string; onChanged?: () => void; className?: string }) {
  const { t, i18n } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const { seen, markSeen } = useSeenFeature('feat-sites-keep-awake');
  const hintId = useId();
  const key = `keep-awake-${siteName}`;
  const at = new Date(until);
  if (Number.isNaN(at.getTime())) return null;
  const time = new Intl.DateTimeFormat(i18n.language || 'en', { hour: 'numeric', minute: '2-digit' }).format(at);
  return (
    <div className={cn('flex min-w-0 flex-wrap items-center gap-2', className)}>
      <StatusPill state="muted" title={t('sites.awake.hint')} className="shrink-0 whitespace-nowrap">
        {t('sites.awake.until', { time })}
      </StatusPill>
      <Button
        size="sm"
        busy={isBusy(key)}
        aria-describedby={hintId}
        onClick={() => {
          markSeen();
          void runAction({
            key,
            label: t('sites.awake.keep'),
            startToast: false,
            successMessage: t('sites.awake.kept', { name: siteName }),
            run: async () => {
              // This button goes away: the pill / title takes focus, as after Wake.
              sleepFocus.request(siteName, 'awake');
              try {
                await envkit.sitesActions.wake(siteName);
              } catch (err) {
                sleepFocus.cancel(siteName);
                throw err;
              }
              sleepFocus.touch(siteName, 'awake');
              await refresh();
              onChanged?.();
            },
          });
        }}
      >
        {!isBusy(key) && <Icon name="sun" size={14} />}
        <span>{t('sites.awake.keep')}</span>
      </Button>
      {!seen && <NewDot title={t('nav.newFeature')} />}
      <span id={hintId} className="sr-only">
        {t('sites.awake.hint')}
      </span>
    </div>
  );
}
