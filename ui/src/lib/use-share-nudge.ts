import { useCallback, useEffect, useState } from 'react';
import { envkit } from '@/lib/envkit';
import { track } from '@/lib/analytics';
import {
  SHARE_NUDGE_EVENT,
  browserStorage,
  emitShareNudgeChange,
  noteNudgeDismissed,
  noteNudgeShown,
  readShareNudge,
  rememberShared,
  shareNudgeEligible,
  shareNudgeRetired,
  siteHost,
  type ShareNudgeState,
} from '@/lib/share-nudge';

const storage = browserStorage;
const emitChange = emitShareNudgeChange;

function read(): ShareNudgeState {
  const s = storage();
  // No storage: behave as retired so the hint never shows (and never nags).
  return s ? readShareNudge(s) : { opened: [], shown: [], dismissals: 0, shared: true };
}

export interface ShareNudge {
  visible: boolean;
  /** The user followed the hint into the share flow. */
  accept: () => void;
  dismiss: () => void;
}

/**
 * The share hint for one site page. Waits for the live share list first (a
 * site already shared retires the hint before it can flash), then latches
 * visible for this page visit once the site qualifies, recording it as shown
 * — so it never comes back for that site.
 */
export function useShareNudge(url: string | null | undefined, enabled: boolean): ShareNudge {
  const host = url ? siteHost(url) : null;
  const [state, setState] = useState<ShareNudgeState>(read);
  const [checked, setChecked] = useState(false);
  const [latched, setLatched] = useState<string | null>(null);
  const [closed, setClosed] = useState(false);

  useEffect(() => {
    const onChange = () => setState(read());
    window.addEventListener(SHARE_NUDGE_EVENT, onChange);
    return () => window.removeEventListener(SHARE_NUDGE_EVENT, onChange);
  }, []);

  useEffect(() => {
    let alive = true;
    envkit.share
      .state()
      .then((shares) => {
        if (shares.length > 0) rememberShared();
      })
      .catch(() => {})
      .finally(() => {
        if (alive) setChecked(true);
      });
    return () => {
      alive = false;
    };
  }, []);

  // A different site on the same page instance starts fresh.
  useEffect(() => {
    setLatched(null);
    setClosed(false);
  }, [host]);

  useEffect(() => {
    if (!enabled || !checked || !host || latched === host) return;
    if (!shareNudgeEligible(state, host)) return;
    setLatched(host);
    const s = storage();
    if (s) {
      noteNudgeShown(s, host);
      emitChange();
    }
    track('share.nudge_shown', {});
  }, [enabled, checked, host, latched, state]);

  const accept = useCallback(() => {
    track('share.nudge_clicked', {});
    setClosed(true);
  }, []);

  const dismiss = useCallback(() => {
    const s = storage();
    if (s) {
      noteNudgeDismissed(s);
      emitChange();
    }
    track('share.nudge_dismissed', {});
    setClosed(true);
  }, []);

  const visible = enabled && latched !== null && latched === host && !closed && !shareNudgeRetired(state);
  return { visible, accept, dismiss };
}
