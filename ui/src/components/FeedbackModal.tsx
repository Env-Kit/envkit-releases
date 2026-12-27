import { useCallback, useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from 'react';
import { AnimatePresence, motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { Button, IconButton, Textarea } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import { track } from '@/lib/analytics';
import { ENVKIT_TRUSTPILOT_REVIEW_URL } from '@/lib/constants';
import { canSendFeedback, laterAction, shouldAskFeedback, SNOOZE_DAYS, type FeedbackTelemetry } from '@/lib/feedback-ask';
import { STAR_PROMPT_AFTER_RATING_EVENT } from '@/lib/star-prompt';
import { useStore } from '@/lib/store';
import { uiBusy } from '@/lib/ui-busy';
import { usePrefersReducedMotion } from '@/lib/use-prefers-reduced-motion';
import { cn } from '@/lib/utils';
import { useSupportConfig } from '@/lib/use-support';
import type { FeedbackState } from '@shared/ipc';

/** Fire to open the rating card from anywhere (e.g. a Settings button). */
export const OPEN_FEEDBACK_EVENT = 'envkit:open-feedback';
export function openFeedback(): void {
  window.dispatchEvent(new CustomEvent(OPEN_FEEDBACK_EVENT));
}

// At most one send per hour — a light anti-spam guard, enforced when Send is
// clicked (NOT by disabling the button), so it never looks broken.
const RATE_LIMIT_MS = 60 * 60 * 1000;
/** First look a minute after launch (or after the window comes back), then every 15 minutes. */
const FIRST_CHECK_MS = 60_000;
const CHECK_EVERY_MS = 15 * 60_000;

type Mode = 'auto' | 'manual';
type View = 'rate' | 'thanks' | 'review';

/**
 * "Rate EnvKit": a small, non-modal strip in the bottom corner (it never takes focus on its own).
 * Collapsed it is one line: "Enjoying EnvKit?", five small stars and ×. Picking a star opens the
 * optional message and Send.
 *
 * It asks on its own only after someone has really used the app (lib/feedback-ask.ts: 3+ days
 * since the install was first seen, used on 3+ different days, a site or a running service, not
 * the first session after an install/update, not snoozed, and only when feedback can be sent),
 * and never over a dialog, the tour, the update notice or while the window is hidden. The inputs
 * live in the engine (envkit-core feedback.rs, machine-state.json). × or Escape on an auto ask is
 * "not now": it waits 14 days once, the second time ends the auto-asks. Settings → Rate EnvKit
 * opens the same strip with focus on the stars; when usage data is off it says so calmly and
 * offers to turn it on (a dev/test build or ENVKIT_NO_TELEMETRY only says why). A 4–5 star
 * rating ends on a short thank-you with a Trustpilot review link and, when the support card is
 * on, a quiet Ko-fi link; the GitHub star is asked once, by StarPrompt, after this card closes.
 */
export function FeedbackModal() {
  const { t } = useTranslation();
  const support = useSupportConfig();
  const { status, refresh } = useStore();
  const reducedMotion = usePrefersReducedMotion();
  const [open, setOpen] = useState(false);
  const [mode, setMode] = useState<Mode>('auto');
  const [view, setView] = useState<View>('rate');
  const [rating, setRating] = useState(0);
  const [hover, setHover] = useState(0);
  const [message, setMessage] = useState('');
  const [sending, setSending] = useState(false);
  const [limitedNote, setLimitedNote] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [lastSent, setLastSent] = useState(0);
  const [telemetry, setTelemetry] = useState<FeedbackTelemetry | undefined>(undefined);
  const [turningOn, setTurningOn] = useState(false);
  const stateRef = useRef<FeedbackState | null>(null);
  const freshSession = useRef(true);
  const openRef = useRef(false);
  openRef.current = open;
  const starRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const turnOnRef = useRef<HTMLButtonElement | null>(null);
  const closeRef = useRef<HTMLButtonElement | null>(null);
  const returnFocus = useRef<Element | null>(null);

  const api = envkit.feedback;
  const canAutoAsk = typeof api.touch === 'function';
  const canSend = canSendFeedback(telemetry);

  const takeState = useCallback((s: FeedbackState) => {
    stateRef.current = { ...(stateRef.current ?? {}), ...s };
    setLastSent(s.lastSentMs || 0);
    setTelemetry(s.telemetry);
  }, []);

  // A real success: a site exists or a service runs. Recorded once, kept by the engine.
  const succeeded = (status?.sites?.length ?? 0) > 0 || (status?.services ?? []).some((s) => s.state === 'running');
  useEffect(() => {
    if (!succeeded || !canAutoAsk || stateRef.current?.hadSuccess) return;
    if (stateRef.current) stateRef.current = { ...stateRef.current, hadSuccess: true };
    void api.markSuccess?.().catch(() => {});
  }, [succeeded, canAutoAsk, api]);

  // When to ask on its own.
  useEffect(() => {
    if (!canAutoAsk) return;
    let alive = true;
    let timer: number | null = null;
    const schedule = (ms: number) => {
      if (timer) window.clearTimeout(timer);
      timer = window.setTimeout(() => void check(), ms);
    };
    const check = async () => {
      if (!alive) return;
      if (!openRef.current && !document.hidden) {
        try {
          const s = await api.touch!(true);
          takeState(s);
          const ask = shouldAskFeedback({
            nowMs: Date.now(),
            firstSeenMs: s.firstSeenMs ?? 0,
            activeDays: s.activeDays ?? 0,
            hadSuccess: Boolean(s.hadSuccess),
            given: s.given,
            prompted: s.prompted,
            snoozeUntilMs: s.snoozeUntilMs ?? 0,
            snoozeCount: s.snoozeCount ?? 0,
            freshSession: freshSession.current,
            canSend: canSendFeedback(s.telemetry),
          });
          if (alive && ask && !uiBusy() && !openRef.current) {
            setMode('auto');
            setView('rate');
            setOpen(true);
          }
        } catch {
          // engine unavailable: look again later
        }
      }
      if (alive && !document.hidden) schedule(CHECK_EVERY_MS);
    };
    // The launch itself (maybe hidden, at login): records the first-seen time and whether this
    // is the first session on this version. It never counts as a day of use.
    void api
      .touch!(false)
      .then((s) => {
        takeState(s);
        freshSession.current = s.freshVersion;
      })
      .catch(() => {})
      .finally(() => {
        if (alive && !document.hidden) schedule(FIRST_CHECK_MS);
      });
    const onVisibility = () => {
      if (document.hidden) {
        if (timer) window.clearTimeout(timer);
        timer = null;
      } else {
        schedule(FIRST_CHECK_MS);
      }
    };
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      alive = false;
      if (timer) window.clearTimeout(timer);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [canAutoAsk, api, takeState]);

  const reset = () => {
    setView('rate');
    setLimitedNote(false);
    setSendError(null);
    setRating(0);
    setHover(0);
    setMessage('');
  };

  const hide = useCallback(() => {
    setOpen(false);
    const back = returnFocus.current;
    returnFocus.current = null;
    if (back instanceof HTMLElement && back.isConnected) back.focus({ preventScroll: true });
    window.setTimeout(reset, 250);
  }, []);

  /** Focus what the strip offers first: the stars, else "Turn on usage data", else ×. */
  const focusFirst = useCallback(() => {
    window.setTimeout(() => {
      const target = starRefs.current[0] ?? turnOnRef.current ?? closeRef.current;
      target?.focus({ preventScroll: true });
    }, 60);
  }, []);

  // The manual open (Settings): the same strip, focus on the stars (or on why it can't send).
  useEffect(() => {
    const onOpen = () => {
      reset();
      returnFocus.current = document.activeElement;
      setMode('manual');
      setOpen(true);
      void api
        .state()
        .then((s) => {
          takeState(s);
          focusFirst();
        })
        .catch(() => focusFirst());
    };
    window.addEventListener(OPEN_FEEDBACK_EVENT, onOpen);
    return () => window.removeEventListener(OPEN_FEEDBACK_EVENT, onOpen);
  }, [api, takeState, focusFirst]);

  /** "Not now" (× or Escape on an auto ask): wait SNOOZE_DAYS once; the second time ends the auto-asks. */
  const later = () => {
    if (laterAction(stateRef.current?.snoozeCount ?? 0) === 'snooze' && api.snooze) {
      void api.snooze(SNOOZE_DAYS).catch(() => {});
      if (stateRef.current) stateRef.current = { ...stateRef.current, snoozeCount: (stateRef.current.snoozeCount ?? 0) + 1 };
    } else {
      void api.markPrompted().catch(() => {});
    }
    hide();
  };

  /** One click from the strip: the same switch as Settings → General → About. */
  const turnOnUsageData = async () => {
    if (turningOn) return;
    setTurningOn(true);
    try {
      await envkit.settings.save({ general: { telemetry: true } });
      const s = await api.state();
      takeState(s);
      focusFirst();
      void refresh();
    } catch {
      // the note stays; Settings → General → About has the same switch
    } finally {
      setTurningOn(false);
    }
  };

  const submit = async () => {
    if (!rating || sending) return;
    // Rate limit is enforced HERE, not by disabling Send.
    if (Date.now() - lastSent < RATE_LIMIT_MS) {
      setLimitedNote(true);
      return;
    }
    setSending(true);
    setSendError(null);
    try {
      const res = await api.send({ rating, message: message.trim() || undefined });
      if (!res.ok) {
        // Usage data went off while the strip was open: show the calm note, not an error.
        const s = await api.state().catch(() => null);
        if (s && !canSendFeedback(s.telemetry)) {
          takeState(s);
          return;
        }
        setSendError(res.error || t('feedback.sendFailed'));
        return;
      }
      void api.markPrompted().catch(() => {});
      setLastSent(Date.now()); // send() persisted given + lastSent engine-side
      if (rating >= 4) {
        setView('review');
        // The one-time GitHub star card follows in this corner once this card has closed.
        window.dispatchEvent(new CustomEvent(STAR_PROMPT_AFTER_RATING_EVENT));
      } else {
        setView('thanks');
        window.setTimeout(hide, 2500);
      }
    } finally {
      setSending(false);
    }
  };

  const reviewOnTrustpilot = () => {
    track('feedback.trustpilot_click', { from: 'feedback' });
    void envkit.shell.openExternal(ENVKIT_TRUSTPILOT_REVIEW_URL);
    hide();
  };

  // The Ko-fi ask on the 4–5★ thank-you view only.
  const supportAsk = open && view === 'review' && support.enabled && Boolean(support.url);
  useEffect(() => {
    if (supportAsk) track('support.prompt_shown', { from: 'feedback' });
  }, [supportAsk]);

  const supportOnKofi = () => {
    track('support.click', { from: 'feedback' });
    void envkit.shell.openExternal(support.url);
    hide();
  };

  // Stars are one radio group: Tab reaches the checked (or first) star, arrows move and pick.
  const onStarKey = (e: ReactKeyboardEvent<HTMLButtonElement>, n: number) => {
    const rtl = document.documentElement.dir === 'rtl';
    const fwd = rtl ? 'ArrowLeft' : 'ArrowRight';
    const back = rtl ? 'ArrowRight' : 'ArrowLeft';
    let next = 0;
    if (e.key === fwd || e.key === 'ArrowDown') next = Math.min(5, n + 1);
    else if (e.key === back || e.key === 'ArrowUp') next = Math.max(1, n - 1);
    else if (e.key === 'Home') next = 1;
    else if (e.key === 'End') next = 5;
    if (!next) return;
    e.preventDefault();
    setRating(next);
    starRefs.current[next - 1]?.focus();
  };

  const rateView = view === 'rate';
  const showStars = rateView && canSend;
  const expanded = showStars && rating > 0;
  const blocked = rateView && !canSend;
  const wide = expanded || blocked || view === 'review';
  const active = hover || rating;
  const notNow = mode === 'auto' && rateView;

  return (
    <AnimatePresence>
      {open && (
        <motion.section
          role="region"
          aria-labelledby="feedback-card-title"
          data-feedback-card
          onKeyDown={(e) => {
            if (e.key !== 'Escape' || sending) return;
            // A half-typed message is never lost to a stray Escape.
            if (rateView && message.trim()) return;
            e.stopPropagation();
            if (notNow) later();
            else hide();
          }}
          className={cn(
            'fixed bottom-4 end-4 z-[var(--z-toast)] max-w-[calc(100vw-2rem)] overflow-hidden rounded-xl border border-border bg-popover shadow-lg',
            wide && 'w-[20rem]',
          )}
          initial={reducedMotion ? { opacity: 0 } : { opacity: 0, y: 8 }}
          animate={{ opacity: 1, y: 0 }}
          exit={reducedMotion ? { opacity: 0 } : { opacity: 0, y: 6 }}
          transition={{ duration: reducedMotion ? 0.12 : 0.18, ease: 'easeOut' }}
        >
          <div className="flex items-center gap-2 py-1.5 pe-1.5 ps-3">
            <Icon
              aria-hidden
              name={view === 'rate' ? 'star' : 'check'}
              size={14}
              className={cn('shrink-0', view === 'rate' ? 'text-primary' : 'text-success')}
            />
            <h2
              id="feedback-card-title"
              className="min-w-0 flex-1 truncate text-xs font-medium text-foreground"
              aria-live={rateView ? undefined : 'polite'}
            >
              {view === 'thanks' ? t('feedback.thanks') : view === 'review' ? t('feedback.starTitle') : t('feedback.title')}
            </h2>
            {showStars && (
              <div
                className="flex shrink-0 items-center"
                role="radiogroup"
                aria-label={t('feedback.rating')}
                onMouseLeave={() => setHover(0)}
              >
                {[1, 2, 3, 4, 5].map((n) => (
                  <button
                    key={n}
                    ref={(el) => {
                      starRefs.current[n - 1] = el;
                    }}
                    type="button"
                    role="radio"
                    aria-checked={rating === n}
                    aria-label={t('ux3.stars', { count: n })}
                    tabIndex={(rating || 1) === n ? 0 : -1}
                    onMouseEnter={() => setHover(n)}
                    onClick={() => setRating(n)}
                    onKeyDown={(e) => onStarKey(e, n)}
                    disabled={sending}
                    className="inline-flex size-6 items-center justify-center rounded-md transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
                  >
                    <Icon
                      name={n <= active ? 'starFilled' : 'star'}
                      size={15}
                      className={cn('transition-colors', n <= active ? 'text-primary' : 'text-text-muted')}
                    />
                  </button>
                ))}
              </div>
            )}
            <IconButton
              ref={closeRef}
              size="xs"
              label={notNow ? t('feedback.notNow') : t('titlebar.close')}
              onClick={notNow ? later : hide}
              disabled={sending}
              className="shrink-0 border-transparent bg-transparent"
            >
              <Icon name="dismiss" size={13} aria-hidden />
            </IconButton>
          </div>

          {expanded && (
            <motion.div
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              transition={reducedMotion ? { duration: 0 } : { duration: 0.16, ease: 'easeOut' }}
              className="px-3 pb-3"
            >
              <Textarea
                value={message}
                onChange={(e) => setMessage(e.target.value)}
                placeholder={t('feedback.placeholder')}
                aria-label={t('feedback.placeholder')}
                rows={2}
                maxLength={1800}
                className="resize-none text-xs"
              />
              {(limitedNote || sendError) && (
                <p role="status" className="mt-2 text-xs leading-relaxed text-text-secondary">
                  {limitedNote ? t('feedback.rateLimited') : sendError}
                </p>
              )}
              <div className="mt-2 flex justify-end">
                <Button size="sm" variant="primary" onClick={() => void submit()} busy={sending} disabled={sending}>
                  {t('feedback.send')}
                </Button>
              </div>
            </motion.div>
          )}

          {blocked && (
            <div className="px-3 pb-3" role="status">
              <p className="text-xs leading-relaxed text-text-secondary">
                {telemetry === 'off'
                  ? t('feedback.offNote')
                  : telemetry === 'env'
                    ? t('feedback.envNote')
                    : t('feedback.buildNote')}
              </p>
              {telemetry === 'off' && (
                <div className="mt-2 flex justify-end">
                  <Button
                    ref={turnOnRef}
                    size="sm"
                    variant="outline"
                    onClick={() => void turnOnUsageData()}
                    busy={turningOn}
                  >
                    {t('feedback.turnOn')}
                  </Button>
                </div>
              )}
            </div>
          )}

          {view === 'review' && (
            <div className="px-3 pb-3">
              <Button size="sm" variant="outline" onClick={reviewOnTrustpilot}>
                {t('feedback.trustpilotCta')}
              </Button>
              {supportAsk && (
                <p className="mt-2.5 border-t border-border/60 pt-2 text-xs text-text-muted">
                  {t('feedback.supportPrompt')}{' '}
                  <Button variant="link" size="sm" className="font-medium text-foreground" onClick={supportOnKofi}>
                    <Icon name="heart" size={12} aria-hidden />
                    {t('feedback.supportLink')}
                  </Button>
                </p>
              )}
            </div>
          )}
        </motion.section>
      )}
    </AnimatePresence>
  );
}
