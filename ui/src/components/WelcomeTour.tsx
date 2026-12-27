import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';
import { useTranslation } from 'react-i18next';
import { AnimatePresence, motion } from 'motion/react';
import { Button } from '@/components/ui/primitives';
import { useHiddenNav } from '@/lib/sidebar-hidden';
import { Icon, type IconName } from '@/components/Icon';

const TOUR_DONE_KEY = 'envkit-tour-done';
/** Dispatch this to (re)open the tour — fired when onboarding completes, or from Settings. */
export const REPLAY_TOUR_EVENT = 'envkit:replay-tour';

/**
 * Ordered steps. Each (except welcome/done) navigates to a real route and
 * spotlights its sidebar item (`nav`, matched via `[data-tour-nav]`), so the user
 * actually VISITS each tab while the card explains it. Copy lives in i18n:
 * `tour.steps.<key>.title|body` plus `p1…p<points>`, the short "what you can do here" lines.
 */
export interface TourStep {
  key: string;
  icon: IconName;
  route?: string;
  nav?: string;
  points: number;
}
export const TOUR_STEPS: TourStep[] = [
  // No route: the tour starts over the page onboarding's Done just opened (the
  // user's new site), and only moves on when they step forward.
  { key: 'welcome', icon: 'sparkles', points: 0 },
  { key: 'dashboard', icon: 'navDashboard', route: '/', nav: '/', points: 2 },
  { key: 'sites', icon: 'navSites', route: '/sites', nav: '/sites', points: 3 },
  { key: 'services', icon: 'navServices', route: '/services', nav: '/services', points: 2 },
  { key: 'databases', icon: 'navDatabases', route: '/databases', nav: '/databases', points: 2 },
  { key: 'tools', icon: 'tools', route: '/tools', nav: '/tools', points: 2 },
  { key: 'debug', icon: 'navLogs', route: '/logs', nav: '/logs', points: 3 },
  { key: 'servers', icon: 'server', route: '/servers', nav: '/servers', points: 2 },
  { key: 'ai', icon: 'sparkles', route: '/ai', nav: '/ai', points: 2 },
  { key: 'settings', icon: 'settings', route: '/settings', nav: '/settings', points: 2 },
  { key: 'done', icon: 'check', points: 0 },
];

export function markTourSeen(): void {
  try {
    localStorage.setItem(TOUR_DONE_KEY, '1');
  } catch {
    /* private mode — the tour just shows again next launch, harmless */
  }
}

/** Clear the "seen" flag (so the tour runs again on next launch) and reopen it now. */
export function resetTour(): void {
  try {
    localStorage.removeItem(TOUR_DONE_KEY);
  } catch {
    /* ignore */
  }
  window.dispatchEvent(new Event(REPLAY_TOUR_EVENT));
}

interface Place {
  key: string;
  icon: IconName;
  label: string;
  to: { path: string; state?: unknown };
}

/**
 * First-run guided tour: walks the user THROUGH EnvKit's tabs. As they step, the
 * tour navigates to each page and glides a spotlight onto the matching sidebar
 * item, with a floating card over the live page (not a blocking modal).
 * Skippable; shown once (localStorage), replayable from Settings.
 *
 * It never leaves the user on whatever page it happened to stop at: Skip / Esc go
 * back to the page the tour started on (after onboarding, their new site), and the
 * last step offers where to go next.
 */
export function WelcomeTour() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const location = useLocation();
  // A step spotlights its sidebar entry, so an entry the user hid has no step.
  const hiddenNav = useHiddenNav();
  const STEPS = useMemo(() => TOUR_STEPS.filter((s) => !s.nav || !hiddenNav.includes(s.nav)), [hiddenNav]);
  const [open, setOpen] = useState(false);
  const [i, setI] = useState(0);
  const [spot, setSpot] = useState<{ top: number; left: number; width: number; height: number } | null>(null);
  /** The sidebar the item lives in: the card sits inside it, so the page stays uncovered. */
  const [rail, setRail] = useState<{ left: number; width: number; top: number; bottom: number } | null>(null);
  const cardRef = useRef<HTMLDivElement>(null);
  const [cardH, setCardH] = useState(200);
  // The card's height decides where it can sit. Watched, not measured once: a step's content
  // swaps in after the previous one fades out, so the height changes after the step does.
  useLayoutEffect(() => {
    const card = cardRef.current;
    if (!open || !card) return;
    setCardH(card.offsetHeight);
    const ro = new ResizeObserver(() => setCardH(card.offsetHeight));
    ro.observe(card);
    return () => ro.disconnect();
  }, [open]);
  /** Where the user was when the tour began: the way back when it ends. */
  const [start, setStart] = useState('/');

  // Only when asked for (the wizard's last screen, Settings): it used to open over a new user's first site.
  useEffect(() => {
    const onReplay = () => {
      setI(0);
      setOpen(true);
    };
    window.addEventListener(REPLAY_TOUR_EVENT, onReplay);
    return () => window.removeEventListener(REPLAY_TOUR_EVENT, onReplay);
  }, []);

  // The welcome step does not navigate, so the page under it is where the user started
  // (onboarding navigates to the new site right after it opens the tour).
  const here = location.pathname + location.search;
  useEffect(() => {
    if (open && i === 0) setStart(here);
  }, [open, i, here]);

  const step = STEPS[i];
  const last = i === STEPS.length - 1;

  // Navigate to the step's route as it becomes active so the user sees the page.
  useEffect(() => {
    if (open && step.route) navigate(step.route);
  }, [open, i, step.route, navigate]);

  // Measure the sidebar item to spotlight (after navigation paints + on resize).
  const measure = useCallback(() => {
    if (!step.nav) {
      // Welcome / done: no item, but the card still lives in the sidebar, at its foot.
      const aside = document.querySelector('aside')?.getBoundingClientRect();
      setSpot(null);
      setRail(aside ? { left: aside.left, width: aside.width, top: aside.top, bottom: aside.bottom } : null);
      return;
    }
    const el = document.querySelector<HTMLElement>(`[data-tour-nav="${step.nav}"]`);
    if (!el) {
      setSpot(null);
      setRail(null);
      return;
    }
    const aside = el.closest('aside')?.getBoundingClientRect();
    setRail(aside ? { left: aside.left, width: aside.width, top: aside.top, bottom: aside.bottom } : null);
    // A short window can hide the lower sidebar items (Logs, Servers): bring the one we point at in.
    el.scrollIntoView({ block: 'nearest' });
    const r = el.getBoundingClientRect();
    setSpot({ top: r.top - 5, left: r.left - 5, width: r.width + 10, height: r.height + 10 });
  }, [step.nav]);

  useLayoutEffect(() => {
    if (!open) return;
    const id = requestAnimationFrame(measure); // let the route paint first
    window.addEventListener('resize', measure);
    return () => {
      cancelAnimationFrame(id);
      window.removeEventListener('resize', measure);
    };
  }, [open, i, measure]);

  /** End the tour. With no destination the user goes back to where they started. */
  const close = useCallback(
    (to?: Place['to']) => {
      markTourSeen();
      setOpen(false);
      setSpot(null);
      if (to) navigate(to.path, to.state ? { state: to.state } : undefined);
      else navigate(start);
    },
    [navigate, start],
  );

  /** Close where the user is (the last step: nothing more to show, no choice forced). */
  const dismiss = useCallback(() => {
    markTourSeen();
    setOpen(false);
    setSpot(null);
  }, []);

  // On the last step a click anywhere outside the card just closes it: the "where to next"
  // rows are an offer, not a gate. (Earlier steps keep the page usable without ending the tour.)
  useEffect(() => {
    if (!open || !last) return;
    const onDown = (e: PointerEvent) => {
      const card = document.querySelector('[data-tour-card]');
      if (card && e.target instanceof Node && !card.contains(e.target)) dismiss();
    };
    // Next tick: the click that opened this step must not count as "outside".
    const id = window.setTimeout(() => window.addEventListener('pointerdown', onDown, true), 0);
    return () => {
      window.clearTimeout(id);
      window.removeEventListener('pointerdown', onDown, true);
    };
  }, [open, last, dismiss]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') (last ? dismiss() : close());
      // Mirrored in right-to-left languages: the arrow that points "onward" goes forward.
      const rtl = document.documentElement.dir === 'rtl';
      const forward = rtl ? 'ArrowLeft' : 'ArrowRight';
      const back = rtl ? 'ArrowRight' : 'ArrowLeft';
      if (e.key === forward && !last) setI((n) => n + 1);
      if (e.key === back && i > 0) setI((n) => n - 1);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, i, last, close, dismiss]);

  // Focus moves to the card when the tour opens (it is not modal: the page stays usable) and
  // goes back to where it was when it closes.
  useEffect(() => {
    if (!open) return;
    const previous = document.activeElement;
    const id = window.setTimeout(() => {
      const card = document.querySelector<HTMLElement>('[data-tour-card]');
      if (card && !card.contains(document.activeElement)) card.focus({ preventScroll: true });
    }, 0);
    return () => {
      window.clearTimeout(id);
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus({ preventScroll: true });
    };
  }, [open]);

  // Where the last step can send the user. "Back" only when they started somewhere other
  // than the Dashboard, which has its own row.
  const places: Place[] = [
    ...(start !== '/'
      ? [{ key: 'back', icon: 'chevronLeft' as IconName, label: t('tour.goBack'), to: { path: start } }]
      : []),
    { key: 'create', icon: 'plus', label: t('tour.goCreate'), to: { path: '/sites', state: { intent: 'new' } } },
    { key: 'dashboard', icon: 'navDashboard', label: t('tour.goDashboard'), to: { path: '/' } },
  ];

  // Where the card goes. In the sidebar, under the item it explains (above it when the item is
  // low), with a pointer at it: the page itself stays uncovered. A sidebar too narrow for the card
  // (collapsed) puts it beside the item instead. Welcome / done: at the sidebar's foot.
  const vw = typeof window === 'undefined' ? 1200 : window.innerWidth;
  const vh = typeof window === 'undefined' ? 800 : window.innerHeight;
  const GAP = 10;
  let cardW = 320;
  let pos: { top: number; left: number } | null = null;
  let pointer: { edge: 'top' | 'bottom' | 'start' | 'end'; at: number } | null = null;
  if (spot && rail && rail.width >= 200) {
    cardW = rail.width - 16;
    const left = rail.left + 8;
    const below = spot.top + spot.height + GAP;
    const fitsBelow = below + cardH <= Math.min(vh, rail.bottom) - 8;
    const top = fitsBelow ? below : Math.max(rail.top + 8, spot.top - GAP - cardH);
    pos = { top, left };
    pointer = { edge: fitsBelow ? 'top' : 'bottom', at: Math.max(16, Math.min(spot.left + spot.width / 2 - left, cardW - 16)) };
  } else if (!spot && rail && rail.width >= 200) {
    cardW = rail.width - 16;
    pos = { top: Math.max(rail.top + 8, Math.min(vh, rail.bottom) - cardH - 8), left: rail.left + 8 };
  } else if (spot) {
    const toRight = spot.left + spot.width / 2 < vw / 2;
    const left = toRight ? spot.left + spot.width + GAP : spot.left - GAP - cardW;
    const centre = spot.top + spot.height / 2;
    const top = Math.max(12, Math.min(centre - 28, vh - cardH - 12));
    pos = { top, left: Math.max(12, Math.min(left, vw - cardW - 12)) };
    pointer = { edge: toRight ? 'start' : 'end', at: Math.max(14, Math.min(centre - top, cardH - 14)) };
  }
  const at = pos ?? { top: Math.max(12, vh - cardH - 32), left: Math.max(12, (vw - cardW) / 2) };
  const POINTER: Record<'top' | 'bottom' | 'start' | 'end', string> = {
    top: '-top-[6px] -translate-x-1/2 border-l border-t',
    bottom: '-bottom-[6px] -translate-x-1/2 border-b border-r',
    start: '-left-[6px] -translate-y-1/2 border-b border-l',
    end: '-right-[6px] -translate-y-1/2 border-r border-t',
  };

  return (
    <AnimatePresence>
      {open && (
        <div className="pointer-events-none fixed inset-0 z-[var(--z-modal)]">
          {/* Spotlight: a ring and a faint wash on the item; the page itself is not dimmed. */}
          <AnimatePresence>
            {spot && (
              <motion.div
                key="spot"
                className="absolute rounded-xl bg-primary/10 ring-2 ring-primary"
                initial={{ opacity: 0 }}
                animate={{ opacity: 1, top: spot.top, left: spot.left, width: spot.width, height: spot.height }}
                exit={{ opacity: 0 }}
                transition={{ type: 'spring', stiffness: 380, damping: 32 }}
              />
            )}
          </AnimatePresence>

          <motion.div
            ref={cardRef}
            className="pointer-events-auto absolute max-w-[calc(100vw-1.5rem)] rounded-xl border border-border bg-popover shadow-xl outline-none"
            style={{ width: cardW }}
            data-tour-card
            tabIndex={-1}
            role="dialog"
            aria-modal="false"
            aria-label={t(`tour.steps.${step.key}.title`)}
            initial={{ opacity: 0, scale: 0.97, top: at.top, left: at.left }}
            animate={{ opacity: 1, scale: 1, top: at.top, left: at.left }}
            exit={{ opacity: 0, scale: 0.97 }}
            transition={{ type: 'spring', stiffness: 360, damping: 34 }}
          >
            {/* Pointer at the highlighted item. */}
            {pointer && (
              <span
                aria-hidden
                className={`absolute size-3 rotate-45 border-border bg-popover ${POINTER[pointer.edge]}`}
                style={pointer.edge === 'top' || pointer.edge === 'bottom' ? { left: pointer.at } : { top: pointer.at }}
              />
            )}

            <div className="relative p-4">
              <div className="flex items-center gap-2.5">
                <span className="grid size-7 shrink-0 place-items-center rounded-md bg-primary/12 text-primary">
                  <Icon name={step.icon} size={15} />
                </span>
                <h3 className="min-w-0 flex-1 text-sm font-semibold leading-tight text-foreground">
                  {t(`tour.steps.${step.key}.title`)}
                </h3>
                <span
                  className="shrink-0 text-2xs tabular-nums text-text-muted"
                  aria-label={t('tour.stepCount', { n: i + 1, total: STEPS.length })}
                >
                  {i + 1}/{STEPS.length}
                </span>
                <button
                  type="button"
                  onClick={() => (last ? dismiss() : close())}
                  aria-label={t('tour.close')}
                  title={t('tour.close')}
                  className="-me-1 grid size-6 shrink-0 place-items-center rounded-md text-text-muted transition-colors hover:bg-surface-raised hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
                >
                  <Icon name="dismiss" size={13} />
                </button>
              </div>

              <AnimatePresence mode="wait" initial={false}>
                <motion.div
                  key={step.key}
                  initial={{ opacity: 0 }}
                  animate={{ opacity: 1 }}
                  exit={{ opacity: 0 }}
                  transition={{ duration: 0.12 }}
                >
                  <p className="mt-2 text-[13px] leading-relaxed text-text-secondary">
                    {t(`tour.steps.${step.key}.body`)}
                  </p>

                  {step.points > 0 && (
                    <ul className="mt-2 space-y-1">
                      {Array.from({ length: step.points }, (_, n) => (
                        <li key={n} className="flex items-start gap-2 text-xs leading-snug text-foreground/85">
                          <span className="mt-[5px] size-1 shrink-0 rounded-full bg-primary" aria-hidden />
                          <span>{t(`tour.steps.${step.key}.p${n + 1}`)}</span>
                        </li>
                      ))}
                    </ul>
                  )}

                  {last && (
                    <div className="mt-3 flex flex-col gap-1">
                      {places.map((p) => (
                        <button
                          key={p.key}
                          type="button"
                          onClick={() => close(p.to)}
                          className="group flex items-center gap-2.5 rounded-lg px-1.5 py-2 text-start text-[13px] text-foreground transition-colors hover:bg-primary/8 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
                        >
                          <span className="grid size-6 shrink-0 place-items-center rounded-md bg-surface-raised text-text-secondary group-hover:text-primary">
                            <Icon name={p.icon} size={13} className={p.key === 'back' ? 'rtl:rotate-180' : undefined} />
                          </span>
                          <span className="min-w-0 flex-1 leading-snug">{p.label}</span>
                          <Icon name="chevronRight" size={13} className="shrink-0 text-text-muted rtl:rotate-180" />
                        </button>
                      ))}
                    </div>
                  )}
                </motion.div>
              </AnimatePresence>

              {last && <p className="mt-3 text-2xs text-text-muted">{t('tour.replayHint')}</p>}

              {/* Wraps in a narrow sidebar: the buttons go under "Skip tour" rather than squeeze it. */}
              <div className="mt-3 flex flex-wrap items-center gap-x-2 gap-y-1.5">
                {!last && (
                  <button
                    type="button"
                    onClick={() => close()}
                    className="whitespace-nowrap text-start text-xs text-text-muted transition-colors hover:text-foreground focus-visible:underline focus-visible:outline-none"
                  >
                    {t('tour.skip')}
                  </button>
                )}
                <span className="ms-auto flex shrink-0 items-center gap-2">
                  {i > 0 && (
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={() => setI((n) => n - 1)}
                      aria-label={t('tour.back')}
                      title={t('tour.back')}
                    >
                      <Icon name="chevronLeft" size={14} className="rtl:rotate-180" />
                    </Button>
                  )}
                  {!last && (
                    <Button variant="primary" size="sm" onClick={() => setI((n) => n + 1)}>
                      {t('tour.next')}
                      <Icon name="chevronRight" size={14} className="rtl:rotate-180" />
                    </Button>
                  )}
                </span>
              </div>
            </div>

            {/* Progress along the bottom edge (scaleX: compositor-only). */}
            <div className="h-0.5 overflow-hidden rounded-b-xl bg-border/50" aria-hidden>
              <motion.div
                className="h-full origin-left bg-primary rtl:origin-right"
                initial={false}
                animate={{ scaleX: (i + 1) / STEPS.length }}
                transition={{ type: 'spring', stiffness: 260, damping: 30 }}
              />
            </div>
          </motion.div>
        </div>
      )}
    </AnimatePresence>
  );
}
