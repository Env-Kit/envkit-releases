/**
 * "Star EnvKit on GitHub": one small, non-modal card in the bottom corner, asked once ever.
 *
 * It lives in the same corner as the rating card (FeedbackModal), so both of its moments show in
 * one place, wherever the user is: right after a 4–5★ rating (once the rating card has closed),
 * or once the user has a site served by a running web server and has used EnvKit on 3+ days
 * (lib/star-prompt.ts). It never opens over a dialog, the tour, a toast or the rating card, and
 * the rating card never opens over it (lib/ui-busy.ts). One engine flag covers both moments
 * (feedback.rs `StarPrompt`): written when it shows, then replaced by how it ended.
 *
 * The button tries a one-click star through the GitHub CLI (engine op `github.star`, only on this
 * click); without gh, or signed out, it opens the repo page instead. A star made in the app gets a
 * short thank-you, then the card folds away.
 */
import { useCallback, useEffect, useId, useRef, useState } from 'react';
import { AnimatePresence, motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { Button, IconButton } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { OPEN_FEEDBACK_EVENT } from '@/components/FeedbackModal';
import { track } from '@/lib/analytics';
import { ENVKIT_DISCORD_URL, ENVKIT_GITHUB_URL } from '@/lib/constants';
import { envkit } from '@/lib/envkit';
import { STAR_PROMPT_AFTER_RATING_EVENT, starPromptSource } from '@/lib/star-prompt';
import { runtimeStatus, useStore } from '@/lib/store';
import { uiBusy } from '@/lib/ui-busy';
import { usePrefersReducedMotion } from '@/lib/use-prefers-reduced-motion';
import type { StarPromptSource } from '@shared/analytics-events';
import type { StarPromptOutcome } from '@shared/ipc';
import { coerceWebServer } from '../../../shared/web-server';

/** The milestone isn't looked at in the first minutes of a session: the rating card asks first. */
const SETTLE_MS = 75_000;
/** Read the active-day count again this often while the window is visible. */
const REREAD_MS = 15 * 60_000;
/** While a moment is due but something else is on screen: look again after this. */
const BUSY_RETRY_RATING_MS = 1_000;
const BUSY_RETRY_MILESTONE_MS = 30_000;
/** The thank-you stays this long before the card folds away. */
const THANKS_MS = 1_800;

type Phase = 'ask' | 'starring' | 'thanks';

export function StarPrompt() {
  const { t } = useTranslation();
  const { status, config } = useStore();
  const reducedMotion = usePrefersReducedMotion();
  const titleId = useId();
  const api = envkit.feedback;
  // Only an engine that can remember the outcome may ask: "once ever" must hold.
  const supported = typeof api.markStarPrompt === 'function';

  const [outcome, setOutcome] = useState<StarPromptOutcome | null | undefined>(undefined);
  const [activeDays, setActiveDays] = useState(0);
  const [ratedHigh, setRatedHigh] = useState(false);
  const [settled, setSettled] = useState(false);
  const [source, setSource] = useState<StarPromptSource | null>(null);
  const [phase, setPhase] = useState<Phase>('ask');
  const cardRef = useRef<HTMLElement | null>(null);
  const thanksRef = useRef<HTMLHeadingElement | null>(null);
  const returnFocus = useRef<HTMLElement | null>(null);

  const siteCount = status?.sites?.length ?? 0;
  const webId = coerceWebServer(config?.general?.web_server);
  const webServerRunning = runtimeStatus(status, webId).state === 'running';

  // The engine's outcome and day count, now and again later (touch() counts the days).
  useEffect(() => {
    if (!supported) return;
    let alive = true;
    const read = () => {
      if (document.hidden) return;
      void api
        .state()
        .then((s) => {
          if (!alive) return;
          setOutcome(s.starPrompt ?? null);
          setActiveDays(s.activeDays ?? 0);
        })
        .catch(() => {});
    };
    read();
    const every = window.setInterval(read, REREAD_MS);
    const settle = window.setTimeout(() => alive && setSettled(true), SETTLE_MS);
    document.addEventListener('visibilitychange', read);
    return () => {
      alive = false;
      window.clearInterval(every);
      window.clearTimeout(settle);
      document.removeEventListener('visibilitychange', read);
    };
  }, [supported, api]);

  // A 4–5★ rating just went out.
  useEffect(() => {
    const onRated = () => setRatedHigh(true);
    window.addEventListener(STAR_PROMPT_AFTER_RATING_EVENT, onRated);
    return () => window.removeEventListener(STAR_PROMPT_AFTER_RATING_EVENT, onRated);
  }, []);

  // Decide: when a moment is due and nothing else is on screen, show once.
  useEffect(() => {
    if (!supported || source || outcome === undefined) return;
    const due = (busy: boolean) =>
      starPromptSource({ outcome, ratedHigh, siteCount, webServerRunning, activeDays: settled ? activeDays : 0, busy });
    if (!due(false)) return;
    let timer = 0;
    const onVisible = () => {
      if (document.hidden) return;
      document.removeEventListener('visibilitychange', onVisible);
      check();
    };
    const check = () => {
      // Nothing polls while the window is hidden: look again once it is visible.
      if (document.hidden) {
        document.addEventListener('visibilitychange', onVisible);
        return;
      }
      const next = due(uiBusy());
      if (next) {
        setSource(next);
        setPhase('ask');
        setOutcome('shown');
        void api.markStarPrompt?.('shown').catch(() => {});
        track('star_prompt.shown', { source: next });
      } else {
        timer = window.setTimeout(check, ratedHigh ? BUSY_RETRY_RATING_MS : BUSY_RETRY_MILESTONE_MS);
      }
    };
    timer = window.setTimeout(check, ratedHigh ? 600 : 3_000);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, [supported, source, outcome, ratedHigh, siteCount, webServerRunning, activeDays, settled, api]);

  const close = useCallback(() => {
    const card = cardRef.current;
    if (card && card.contains(document.activeElement)) {
      const back = returnFocus.current;
      if (back && back.isConnected) back.focus({ preventScroll: true });
      else (document.activeElement as HTMLElement | null)?.blur();
    }
    returnFocus.current = null;
    setSource(null);
    setRatedHigh(false);
  }, []);

  const finish = useCallback(
    (result: StarPromptOutcome) => {
      setOutcome(result);
      void api.markStarPrompt?.(result).catch(() => {});
    },
    [api],
  );

  const dismiss = useCallback(() => {
    if (!source || phase !== 'ask') return;
    track('star_prompt.dismissed', { source });
    finish('dismissed');
    close();
  }, [source, phase, finish, close]);

  const star = async () => {
    if (!source || phase !== 'ask') return;
    setPhase('starring');
    let starred = false;
    try {
      starred = Boolean((await envkit.gh.star?.())?.starred);
    } catch {
      // an older engine, or gh failed: the browser below
    }
    track('star_prompt.clicked', { source, method: starred ? 'gh' : 'browser' });
    if (starred) {
      finish('starred');
      setPhase('thanks');
      window.setTimeout(() => thanksRef.current?.focus({ preventScroll: true }), 30);
      window.setTimeout(close, THANKS_MS);
    } else {
      finish('clicked');
      void envkit.shell.openExternal(ENVKIT_GITHUB_URL);
      close();
    }
  };

  // Settings → Rate EnvKit opens the rating card in this corner: step aside (it already showed).
  useEffect(() => {
    if (!source) return;
    const onOpen = () => {
      if (phase === 'ask') close();
    };
    window.addEventListener(OPEN_FEEDBACK_EVENT, onOpen);
    return () => window.removeEventListener(OPEN_FEEDBACK_EVENT, onOpen);
  }, [source, phase, close]);

  const instant = { duration: 0 };
  const thanks = phase === 'thanks';

  return (
    <AnimatePresence>
      {source && (
        <motion.section
          ref={cardRef}
          role="region"
          aria-labelledby={titleId}
          data-star-card
          onFocusCapture={(e) => {
            const from = e.relatedTarget;
            if (from instanceof HTMLElement && !e.currentTarget.contains(from)) returnFocus.current = from;
          }}
          onKeyDown={(e) => {
            if (e.key !== 'Escape' || phase !== 'ask') return;
            e.stopPropagation();
            dismiss();
          }}
          className="fixed bottom-4 end-4 z-[var(--z-toast)] w-[20rem] max-w-[calc(100vw-2rem)] origin-bottom overflow-hidden rounded-xl border border-border bg-popover shadow-lg"
          initial={reducedMotion ? { opacity: 1 } : { opacity: 0, y: 8, scale: 0.98 }}
          animate={{ opacity: 1, y: 0, scale: 1 }}
          exit={reducedMotion ? { opacity: 0, transition: instant } : { opacity: 0, y: 6, scale: 0.97 }}
          transition={reducedMotion ? instant : { duration: 0.22, ease: 'easeOut' }}
        >
          <div className="flex items-center gap-2 py-1.5 pe-1.5 ps-3">
            <motion.span
              key={thanks ? 'filled' : 'outline'}
              aria-hidden
              className="inline-flex shrink-0"
              initial={reducedMotion || !thanks ? false : { scale: 0.6 }}
              animate={{ scale: thanks && !reducedMotion ? [0.6, 1.25, 1] : 1 }}
              transition={reducedMotion ? instant : { duration: 0.3, ease: 'easeOut' }}
            >
              {thanks ? (
                <Icon name="starFilled" size={14} className="text-primary" />
              ) : (
                <Icon name="github" size={14} className="text-foreground" />
              )}
            </motion.span>
            <h2
              id={titleId}
              ref={thanksRef}
              tabIndex={thanks ? -1 : undefined}
              aria-live="polite"
              className="min-w-0 flex-1 truncate text-xs font-medium text-foreground focus:outline-none"
            >
              {thanks ? t('starPrompt.thanks') : t('starPrompt.title')}
            </h2>
            {!thanks && (
              <IconButton
                size="xs"
                label={t('starPrompt.notNow')}
                onClick={dismiss}
                disabled={phase === 'starring'}
                className="shrink-0 border-transparent bg-transparent"
              >
                <Icon name="dismiss" size={13} aria-hidden />
              </IconButton>
            )}
          </div>

          {!thanks && (
            <div className="px-3 pb-3">
              <p className="text-xs leading-relaxed text-text-secondary">{t('starPrompt.body')}</p>
              <div className="mt-2 flex flex-wrap items-center gap-2">
                <Button size="sm" variant="primary" onClick={() => void star()} busy={phase === 'starring'}>
                  <Icon name="starFilled" size={13} aria-hidden />
                  {t('starPrompt.cta')}
                </Button>
                <Button size="sm" variant="ghost" onClick={dismiss} disabled={phase === 'starring'}>
                  {t('starPrompt.notNow')}
                </Button>
              </div>
              <p className="mt-2.5 border-t border-border/60 pt-2 text-xs text-text-muted">
                {t('starPrompt.discordPrompt')}{' '}
                <Button
                  variant="link"
                  size="sm"
                  className="font-medium text-foreground"
                  onClick={() => void envkit.shell.openExternal(ENVKIT_DISCORD_URL)}
                >
                  <Icon name="discord" size={12} aria-hidden />
                  {t('starPrompt.discordLink')}
                </Button>
              </p>
            </div>
          )}
        </motion.section>
      )}
    </AnimatePresence>
  );
}
