/**
 * The Dashboard's "make your first site" prompt: one quiet card for an install that has no site
 * a day (and again three days) after it was installed. One click opens the Sites page's New
 * menu. Never again once a site exists or the user says so. Rules: lib/first-site-nudge.ts.
 *
 * `useFirstSiteNudge` decides; the Dashboard renders the card.
 */
import { memo, useCallback, useEffect, useId, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate } from 'react-router-dom';
import { Icon } from '@/components/Icon';
import { Button } from '@/components/ui/primitives';
import { track } from '@/lib/analytics';
import { envkit } from '@/lib/envkit';
import {
  firstSiteNudgeStage,
  noteFirstSiteNudgeShown,
  readFirstSiteNudge,
  retireFirstSiteNudge,
} from '@/lib/first-site-nudge';
import { useStore } from '@/lib/store';
import type { FirstSiteNudgeStage } from '@shared/analytics-events';

function safeStorage(): Storage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

/**
 * The install's first-seen time, read once per app session and kept, so the Dashboard can decide
 * in its first render and the card never pops in above content that is already on screen.
 * undefined = not read yet, null = could not be read (never show).
 */
let firstSeenMs: number | null | undefined;
let firstSeenRead: Promise<void> | null = null;
function readFirstSeen(): Promise<void> {
  if (!firstSeenRead) {
    firstSeenRead = Promise.resolve()
      .then(() => envkit.feedback.state())
      .then(
        (fb) => {
          firstSeenMs = fb.firstSeenMs ?? 0;
        },
        () => {
          firstSeenMs = null;
        },
      );
  }
  return firstSeenRead;
}
// Start the read as soon as the Dashboard's code loads (it is part of the main bundle), well
// before the first status poll lets the Dashboard draw its rows.
if (typeof window !== 'undefined') void readFirstSeen();

export interface FirstSiteNudgeHandle {
  stage: FirstSiteNudgeStage;
  create: () => void;
  dismiss: () => void;
}

/**
 * null while the card should not show (no stage, a site exists, closed, not decided yet).
 * `paused`: another prompt holds the spot (nothing installed yet); nothing is decided or
 * recorded as shown while paused, so the stage is still due once the pause ends.
 */
export function useFirstSiteNudge({ paused = false }: { paused?: boolean } = {}): FirstSiteNudgeHandle | null {
  const navigate = useNavigate();
  const { status } = useStore();
  const siteCount = status ? (status.sites?.length ?? 0) : null;
  const [seen, setSeen] = useState(firstSeenMs);
  // The stage this Dashboard visit shows; latched so the card doesn't vanish on the next poll.
  const [stage, setStage] = useState<FirstSiteNudgeStage | null>(null);
  const [closed, setClosed] = useState(false);

  useEffect(() => {
    if (seen !== undefined) return;
    let alive = true;
    void readFirstSeen().then(() => {
      if (alive) setSeen(firstSeenMs);
    });
    return () => {
      alive = false;
    };
  }, [seen]);

  // A site exists: never again, even if it is removed later.
  useEffect(() => {
    if (siteCount === null || siteCount === 0) return;
    const s = safeStorage();
    if (s) retireFirstSiteNudge(s);
  }, [siteCount]);

  // Decide once both the status and the install age are known. When the status arrives after
  // the install age (the normal case), the card appears in the same render as the rows below it.
  useEffect(() => {
    if (paused || stage || closed || siteCount !== 0 || seen === undefined || seen === null) return;
    const s = safeStorage();
    // No storage: nothing could remember a dismissal, so never show.
    if (!s || readFirstSiteNudge(s).done) return;
    const now = Date.now();
    const next = firstSiteNudgeStage({ nowMs: now, firstSeenMs: seen, siteCount, state: readFirstSiteNudge(s) });
    if (!next) return;
    noteFirstSiteNudgeShown(s, next, now);
    setStage(next);
    track('first_site.nudge_shown', { stage: next });
  }, [paused, stage, closed, siteCount, seen]);

  const create = useCallback(() => {
    if (!stage) return;
    track('first_site.nudge_clicked', { stage });
    setClosed(true);
    navigate('/sites', { state: { intent: 'new' } });
  }, [stage, navigate]);

  const dismiss = useCallback(() => {
    if (!stage) return;
    const s = safeStorage();
    if (s) retireFirstSiteNudge(s);
    track('first_site.nudge_dismissed', { stage });
    setClosed(true);
  }, [stage]);

  if (paused || !stage || closed || (siteCount ?? 0) > 0) return null;
  return { stage, create, dismiss };
}

export const FirstSiteNudge = memo(function FirstSiteNudge({ nudge }: { nudge: FirstSiteNudgeHandle }) {
  const { t } = useTranslation();
  const titleId = useId();
  return (
    <section
      aria-labelledby={titleId}
      className="flex flex-wrap items-center gap-x-4 gap-y-3 rounded-xl border border-border bg-surface/40 px-4 py-3"
    >
      <Icon name="navSites" size={16} className="shrink-0 text-text-muted" />
      <div className="min-w-0 flex-1">
        <h2 id={titleId} className="text-sm font-medium text-foreground">
          {t('dashboard.firstSite.title')}
        </h2>
        <p className="text-sm text-text-secondary">{t('dashboard.firstSite.body')}</p>
      </div>
      <div className="flex shrink-0 items-center gap-2">
        <Button size="sm" variant="ghost" onClick={nudge.dismiss}>
          {t('dashboard.firstSite.dismiss')}
        </Button>
        <Button size="sm" variant="primary" onClick={nudge.create}>
          <Icon name="plus" size={15} className="-ms-0.5" />
          {t('dashboard.firstSite.create')}
        </Button>
      </div>
    </section>
  );
});
