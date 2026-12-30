/** Settings → General → Updates → "Tell me about" (general.update_notices). */
export const UPDATE_NOTICE_CHOICES = ['all', 'weekly', 'required'] as const;
export type UpdateNoticeChoice = (typeof UPDATE_NOTICE_CHOICES)[number];

/** The saved choice; unset, or a value this version doesn't know, is every update. */
export function updateNoticeChoice(saved: unknown): UpdateNoticeChoice {
  return UPDATE_NOTICE_CHOICES.find((c) => c === saved) ?? 'all';
}

export const UPDATE_NOTICE_WEEK_MS = 7 * 24 * 60 * 60 * 1000;

/**
 * Is the update notice held back now? Never for a required update or a running
 * download (the download has its own "Continue in background"). Otherwise:
 * - "Later" hides that version, available or downloaded, whatever the choice; the
 *   titlebar chip reopens it. #151: this used to be `state === 'available'` only, so
 *   Later on "Update ready" recorded the dismissal and left the modal on screen.
 * - what the user asked for (`byHand`: the chip, or a download they started) shows.
 * - then the choice decides. "weekly" counts from the last time a notice was shown or
 *   put off, for any version. A last time in the future means the clock was set back:
 *   it counts for nothing, or notices would stay away until the clock catches up.
 */
export function updateNoticeHidden(o: {
  required: boolean;
  state: string | undefined;
  version: string | undefined;
  dismissed: string | null;
  /** Null = the settings are not read yet: wait, the chip shows the update meanwhile. */
  choice: UpdateNoticeChoice | null;
  byHand: boolean;
  /** This notice is already up: having just been shown must not take it away. */
  onScreen: boolean;
  lastShown: number | null;
  now: number;
}): boolean {
  if (o.required || !o.version) return false;
  if (o.state !== 'available' && o.state !== 'downloaded') return false;
  if (o.dismissed === o.version) return true;
  if (o.byHand) return false;
  if (o.choice === 'all') return false;
  if (o.choice !== 'weekly') return true;
  if (o.onScreen || o.lastShown === null) return false;
  const since = o.now - o.lastShown;
  return since >= 0 && since < UPDATE_NOTICE_WEEK_MS;
}

const LAST_SHOWN_KEY = 'envkit.updateNotice.lastShown';
const DOWNLOAD_ASKED_KEY = 'envkit.updateNotice.downloadAsked';

/**
 * Did the user start the download that is running or ready? Kept because the window is loaded
 * again after a while in the tray, and "ready to install" must still show then.
 */
export function readUpdateDownloadAsked(): boolean {
  try {
    return localStorage.getItem(DOWNLOAD_ASKED_KEY) === '1';
  } catch {
    return false;
  }
}

export function storeUpdateDownloadAsked(asked: boolean): void {
  try {
    if (asked) localStorage.setItem(DOWNLOAD_ASKED_KEY, '1');
    else localStorage.removeItem(DOWNLOAD_ASKED_KEY);
  } catch {
    // Storage unavailable: it holds until the window is loaded again.
  }
}

/** When a notice was last shown or put off (kept over a restart), or null. */
export function readUpdateNoticeLastShown(): number | null {
  try {
    const at = Number(localStorage.getItem(LAST_SHOWN_KEY));
    return Number.isFinite(at) && at > 0 ? at : null;
  } catch {
    return null;
  }
}

export function storeUpdateNoticeLastShown(at: number): void {
  try {
    localStorage.setItem(LAST_SHOWN_KEY, String(at));
  } catch {
    // Storage unavailable: it holds until the window is loaded again.
  }
}

/**
 * Does a required, downloaded update restart the app on its own countdown? Not while
 * it installs, and not for the release whose install just failed: the same failure
 * would come back every minute (its Restart button still tries).
 */
export function requiredCountdownRuns(o: {
  required: boolean;
  state: string | undefined;
  version: string | undefined;
  installing: boolean;
  failedInstall: string | null;
}): boolean {
  if (!o.required || o.state !== 'downloaded' || o.installing) return false;
  return !(o.version !== undefined && o.failedInstall === o.version);
}
