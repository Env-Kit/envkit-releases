import { useEffect, useMemo, useRef, useState } from 'react';
import { Button, IconButton, Spinner } from '@/components/ui/primitives';
import { AnimatePresence, motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { canDownloadLatest, openLatestDownload } from '@/components/DownloadLatestButton';
import { envkit } from '@/lib/envkit';
import { track } from '@/lib/analytics';
import { parseReleaseNotes, splitCode } from '@/lib/release-notes';
import { updateErrorText } from '@/lib/update-error';
import { setUpdateEngaged, useUpdateStatus } from '@/lib/use-update-status';
import { cn } from '@/lib/utils';
import { useStore } from '@/lib/store';
import { useDocumentHidden } from '@/lib/use-document-hidden';
import {
  readUpdateDownloadAsked,
  readUpdateNoticeLastShown,
  requiredCountdownRuns,
  storeUpdateDownloadAsked,
  storeUpdateNoticeLastShown,
  updateNoticeChoice,
  updateNoticeHidden,
} from '../lib/update-notice-visibility';

/**
 * Reopen the update dialog from anywhere (the titlebar chip). Same pattern as
 * openFeedback(); the handler must also CLEAR the per-session hide flags, or a
 * user who already pressed Later would click the chip and see nothing — which is
 * precisely the case the chip exists for.
 */
export const OPEN_UPDATE_EVENT = 'envkit:open-update';
export function openUpdateNotice(): void {
  window.dispatchEvent(new CustomEvent(OPEN_UPDATE_EVENT));
}

/** Compact byte formatter for download size / speed (MB, GB). */
function fmtBytes(n: number | undefined): string {
  if (!n || n < 0) return '0 MB';
  const mb = n / (1024 * 1024);
  if (mb >= 1024) return `${(mb / 1024).toFixed(1)} GB`;
  return `${mb.toFixed(mb < 10 ? 1 : 0)} MB`;
}

/*
 * Geometry and type scale come from a pinned token sheet
 * (34px buttons, radii 14/9/999, mono only for versions/sizes/speeds,
 * tabular-nums percent, the "old → new" version pill). Colors ride the app
 * THEME TOKENS (primary/surface/border/text-*) so the dialog matches both the
 * light and dark themes instead of carrying its own fixed dark palette.
 */
// Buttons are the shared `Button`: ghost for the secondary actions, primary for the one main action.
// (Ghost/borderless is reserved for a true tertiary like Cancel — there is no
// download-cancel API today, so no ghost button renders in any state.)

/** Signature element: the "old → new" version pill (mono, inset well, tinted chip). */
function VersionPill({ current, next }: { current: string; next: string }) {
  return (
    <span className="mt-1 inline-flex items-center gap-1.5 rounded-full border border-border bg-background/60 py-0.5 pe-[3px] ps-2 font-mono text-2xs">
      {/* dir="ltr" per version: under RTL the bidi algorithm otherwise reorders
          "0.33.0-beta.26" into "beta.26-0.33.0". */}
      <span dir="ltr" className="text-text-muted">{current || '—'}</span>
      {/* Direction-aware: the transition arrow points along reading order. */}
      <span aria-hidden className="inline-block text-text-muted/70 rtl:rotate-180">→</span>
      <span dir="ltr" className="rounded-full bg-primary/15 px-[7px] py-px font-medium text-primary">{next}</span>
    </span>
  );
}

/** Inline text with `code` spans as quiet mono chips. */
function NoteText({ text }: { text: string }) {
  return (
    <>
      {splitCode(text).map((part, i) =>
        part.code ? (
          <code
            key={i}
            dir="ltr"
            className="rounded-[5px] bg-surface-raised px-1 py-px font-mono text-xs text-foreground"
          >
            {part.text}
          </code>
        ) : (
          <span key={i}>{part.text}</span>
        ),
      )}
    </>
  );
}

/**
 * "What's new": the release notes as headed sections of bullets instead of a
 * raw text dump. The well scrolls; a soft fade at the bottom says there is
 * more, and the bottom padding lets the last line scroll clear of it.
 */
function ReleaseNotes({ notes }: { notes: string }) {
  const sections = useMemo(() => parseReleaseNotes(notes), [notes]);
  if (sections.length === 0) return null;
  return (
    <div className="mt-2">
      <div className="overflow-hidden rounded-[10px] border border-border bg-background/50">
        <div className="max-h-52 overflow-y-auto px-3 pb-5 pt-2.5 [mask-image:linear-gradient(to_bottom,black_calc(100%-1.5rem),transparent)]">
          <div className="flex flex-col gap-3.5">
            {sections.map((section, si) => (
              <section key={si}>
                {section.title && (
                  <h3 className="mb-1 text-xs font-semibold text-foreground">{section.title}</h3>
                )}
                <ul className="flex flex-col gap-1.5">
                  {section.items.map((item, ii) =>
                    item.plain ? (
                      <li key={ii} className="text-xs leading-relaxed text-text-secondary">
                        <NoteText text={item.text} />
                      </li>
                    ) : (
                      <li
                        key={ii}
                        className={cn(
                          'flex gap-2 text-xs leading-relaxed text-text-secondary',
                          item.nested && 'ps-4',
                        )}
                      >
                        <span
                          aria-hidden
                          className={cn(
                            'mt-[0.45rem] size-1 shrink-0 rounded-full',
                            item.nested ? 'border border-text-muted' : 'bg-text-muted',
                          )}
                        />
                        <span className="min-w-0">
                          {item.lead && <span className="font-medium text-foreground">{item.lead}: </span>}
                          <NoteText text={item.text} />
                        </span>
                      </li>
                    ),
                  )}
                </ul>
              </section>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}

/**
 * The update notice: a small card in the bottom inline-start corner. Not a modal:
 * no scrim, no focus grab, the app stays usable while it shows
 * (a centred dialog on every new build is in the way). Surfaces available /
 * downloading / ready / installing (and a failed opted-in download) with honest
 * progress; the release notes fold open under "What's new". Put off per version
 * within a session (Later or ×); a fresh launch re-checks; the titlebar chip
 * reopens it. How often it comes by itself is the user's choice
 * (general.update_notices, lib/update-notice-visibility.ts).
 */
export function UpdateNotice() {
  const { t } = useTranslation();
  // Status is shared with the titlebar chip (one IPC subscription); the hide
  // flags below stay LOCAL — that separation is what makes the chip sticky.
  const { current, status, engaged } = useUpdateStatus();
  const [dismissed, setDismissed] = useState<string | null>(null);
  const { config } = useStore();
  const choice = config ? updateNoticeChoice(config.general?.update_notices) : null;
  const [lastShown, setLastShown] = useState(readUpdateNoticeLastShown);
  // The user asked for this update (the chip, a download they started), until Later.
  const [byHand, setByHand] = useState(false);
  const [downloadAsked, setDownloadAsked] = useState(readUpdateDownloadAsked);
  const [onScreen, setOnScreen] = useState(false);
  const windowHidden = useDocumentHidden();
  // Local busy flags so the buttons react INSTANTLY — quitAndInstall takes a beat
  // to tear down windows, and download has a moment before the first progress
  // event, during which the buttons would otherwise look frozen.
  const [installing, setInstalling] = useState(false);
  // The release whose install just failed. A required update's countdown does not
  // fire again for it (the same failure would repeat every minute); its Restart
  // button still tries.
  const [failedInstall, setFailedInstall] = useState<string | null>(null);
  const installTarget = useRef<string | undefined>(undefined);
  const [starting, setStarting] = useState(false);
  // The user sent the update to the background (keep downloading without the modal).
  // It re-surfaces automatically once the download is ready to install.
  const [backgrounded, setBackgrounded] = useState(false);
  // "What's new" folded open in the card (closed by default: the card stays small).
  const [notesOpen, setNotesOpen] = useState(false);

  const state = status?.state;
  // A release marked `<!-- envkit:required -->` (main/update-policy.ts): the main
  // process downloads it by itself; here it means no Later/Esc/scrim dismissal,
  // a restart countdown once it is ready, and an automatic retry after a failure.
  // "Continue in background" stays available while it downloads — required means
  // it cannot be skipped, not that the app is unusable for the next minutes.
  const required = Boolean(status && 'required' in status && status.required);
  /** Seconds until the required update restarts the app on its own (null = no countdown). */
  const [countdown, setCountdown] = useState<number | null>(null);

  useEffect(() => {
    // Clear the transient "starting" spinner once the status moves on (download
    // began, or it errored / went not-available) so the Download button never
    // gets stuck spinning with no way to retry.
    if (state && state !== 'available') setStarting(false);
    // A background download that's now ready: re-surface so the user is prompted
    // to restart & install (the whole point of letting it run in the background).
    if (state === 'downloaded') setBackgrounded(false);
  }, [state]);

  // The titlebar chip reopens the dialog. Clearing both hide flags is the whole
  // job — `show` below is computed from them.
  useEffect(() => {
    const onOpen = () => {
      setDismissed(null);
      setBackgrounded(false);
      setByHand(true);
    };
    window.addEventListener(OPEN_UPDATE_EVENT, onOpen);
    return () => window.removeEventListener(OPEN_UPDATE_EVENT, onOpen);
  }, []);

  const failed = state === 'error' && (engaged || required);
  // The downloaded installer was rejected because this PC doesn't trust EnvKit's
  // self-signed certificate (main/update-failure.ts). Retrying can't fix that —
  // one manual install does — so this failure offers the installer instead.
  const manual =
    failed && status?.state === 'error' && status.reason === 'signature' ? (status.manual ?? null) : null;
  const needsManualInstall = manual !== null;
  // Every other failure: why it failed + the next step (lib/update-error.ts),
  // with Retry and a secondary link to the latest release page.
  const errorInfo = failed && status?.state === 'error' ? updateErrorText(status, t) : null;
  const releasePage =
    failed && !manual && status?.state === 'error' ? (status.manual?.releaseUrl ?? null) : null;
  const relevant =
    state === 'available' || state === 'downloading' || state === 'downloaded';
  // Available and downloaded can be put off with Later; a download in progress
  // keeps the modal (or goes to the background) so the install isn't missed.
  const version =
    status && (status.state === 'available' || status.state === 'downloaded')
      ? status.version
      : undefined;
  // The downloading status carries no version; keep naming the release being
  // fetched so the header pill doesn't vanish the moment Download is pressed.
  const [offered, setOffered] = useState<string | undefined>(undefined);
  useEffect(() => {
    if (version) setOffered(version);
  }, [version]);
  const hidden = updateNoticeHidden({
    required,
    state,
    version,
    dismissed,
    choice,
    byHand: byHand || (state === 'downloaded' && downloadAsked),
    onScreen,
    lastShown,
    now: Date.now(),
  });
  const recordShown = () => {
    const at = Date.now();
    setLastShown(at);
    storeUpdateNoticeLastShown(at);
  };
  const recordAsked = (asked: boolean) => {
    setDownloadAsked(asked);
    storeUpdateDownloadAsked(asked);
  };
  // Only a required update downloads by itself, so any other download was asked for
  // (here, or in Settings) and its "ready to install" is the answer.
  useEffect(() => {
    if (state === 'downloading' && !required) {
      setByHand(true);
      recordAsked(true);
    } else if (state === 'available' || state === 'not-available') {
      recordAsked(false); // that download is gone
    }
    // The offer is gone too: the next release is a new notice.
    if (state === 'not-available') {
      setByHand(false);
      setOnScreen(false);
    }
  }, [state, required]);
  // "Once a week" counts from what the user could see: not from a card that came up
  // while the window was in the tray. The version is gone during each hourly check, so
  // a card that stays up is recorded again after it.
  useEffect(() => {
    if (!version || required) return;
    if (hidden) setOnScreen(false);
    else if (!windowHidden) {
      setOnScreen(true);
      recordShown();
    }
  }, [version, required, hidden, windowHidden]);
  // An install that failed ends the installing state, so the dialog shows the error
  // and its Retry instead of spinning on "Installing update" forever. The failure
  // arrives as an `error` status (or the install call rejects, below).
  const installFailed = () => {
    setInstalling(false);
    setFailedInstall(installTarget.current ?? null);
  };
  useEffect(() => {
    if (installing && state === 'error') installFailed();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [installing, state]);
  const countdownRuns = requiredCountdownRuns({ required, state, version, installing, failedInstall });
  // Backgrounded hides the modal while the download keeps running; 'downloaded'
  // re-surfaces (handled in onStatus) so the install prompt isn't missed, unless
  // the user put that version off with Later (the titlebar chip reopens it).
  // A failed download the user opted into stays visible even when backgrounded.
  const show = (relevant && !hidden && !(backgrounded && state !== 'downloaded')) || failed;

  // update.prompt: once per offered version per session — the status stream
  // re-renders this on every progress tick.
  const prompted = useRef(new Set<string>());
  useEffect(() => {
    if (!show || !version || !current || prompted.current.has(version)) return;
    prompted.current.add(version);
    track('update.prompt', { from: current, to: version, required });
  }, [show, version, current, required]);

  const download = () => {
    setStarting(true);
    setUpdateEngaged(true);
    void envkit.update.download();
  };
  const install = () => {
    if (installing) return;
    setInstalling(true);
    installTarget.current = version ?? offered;
    // Asked for by the user (or their required update): a failure must show.
    setUpdateEngaged(true);
    // Defer so React paints the installing state before the window starts
    // tearing down for quitAndInstall. A rejected call ends the installing state
    // too (typed void, but a bridge may return its promise).
    setTimeout(() => {
      void Promise.resolve(envkit.update.install() as unknown).catch(installFailed);
    }, 50);
  };
  const later = () => {
    if (required) return; // a required update has no Later
    if (version) setDismissed(version);
    setByHand(false);
    recordAsked(false);
    setOnScreen(false);
    recordShown();
    setUpdateEngaged(false);
  };
  // Send the update to the background: start the download if it hasn't begun, then
  // hide the modal. It comes back on its own once it's ready to install.
  const toBackground = () => {
    if (state === 'available') {
      setUpdateEngaged(true);
      void envkit.update.download();
    }
    setBackgrounded(true);
  };
  // After a failure: re-run the check; the status stream walks back to
  // "available" and the Download action returns.
  const retry = () => {
    setUpdateEngaged(false);
    void envkit.update.check();
  };
  const openInstaller = () => {
    if (manual) void envkit.shell.openExternal(manual.installerUrl ?? manual.releaseUrl);
  };
  const openReleasePage = () => {
    // The engine went away mid-update (the new app only): the window finds the newest installer
    // itself, as the "failed to start" banner does.
    if (status?.state === 'error' && status.engineDown === true && canDownloadLatest()) void openLatestDownload();
    else if (releasePage) void envkit.shell.openExternal(releasePage);
  };

  // The states the × / Esc put off with Later; never a required update. Esc acts
  // only while focus is inside the card: a window-wide Esc would close it while
  // the user presses Esc for something else.
  const dismissible = (state === 'available' || failed) && !installing && !required;

  // Required + ready: restart on a countdown so the update cannot be left
  // pending forever, with an honest visible timer and a Restart-now shortcut.
  const REQUIRED_RESTART_SECONDS = 60;
  useEffect(() => {
    if (!countdownRuns) {
      setCountdown(null);
      return;
    }
    setCountdown(REQUIRED_RESTART_SECONDS);
    const timer = setInterval(() => {
      setCountdown((prev) => (prev === null ? null : Math.max(0, prev - 1)));
    }, 1000);
    return () => clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [countdownRuns]);
  useEffect(() => {
    if (countdown === 0) install();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [countdown]);
  // Required + failed (offline, blocked download…): re-check on its own every 30s;
  // the main process restarts the download as soon as the check succeeds. Not for
  // a signature rejection — every retry would download and be rejected again.
  useEffect(() => {
    if (!(required && failed) || needsManualInstall) return;
    const timer = setTimeout(() => void envkit.update.check(), 30_000);
    return () => clearTimeout(timer);
  }, [required, failed, needsManualInstall]);

  const downloading = status?.state === 'downloading' ? status : null;
  const secondsLeft =
    downloading && downloading.bytesPerSecond > 0 && downloading.total > downloading.transferred
      ? Math.max(1, Math.ceil((downloading.total - downloading.transferred) / downloading.bytesPerSecond))
      : null;

  const title = installing
    ? t('update.installingTitle')
    : manual
      ? t('update.manualTitle')
      : failed
        ? t('update.errorTitle')
        : state === 'downloaded'
          ? t('update.readyTitle')
          : state === 'downloading'
            ? t('update.downloadingTitle')
            : required
              ? t('update.requiredTitle')
              : t('update.title');
  // The version pill names the offered release; after a signature rejection it
  // names the one whose installer the button opens.
  const pillVersion = failed ? manual?.version : (version ?? (state === 'downloading' ? offered : undefined));

  // The small × in the corner: puts the card away the same way the text actions
  // do (Later, or keep downloading in the background). A required update and an
  // install in progress have none.
  const close = installing
    ? null
    : state === 'downloading' && !failed
      ? toBackground
      : dismissible || (state === 'downloaded' && !required)
        ? later
        : null;
  const closeLabel = state === 'downloading' && !failed ? t('update.background') : t('update.later');
  const notes = status?.state === 'available' && status.notes ? status.notes : null;

  return (
    <AnimatePresence>
      {show && status && (
        <motion.section
          // A corner card, not a modal: no scrim, no focus grab, the app stays usable.
          // Bottom inline-START so it never sits under the toast stack (bottom-end).
          role="region"
          aria-labelledby="update-notice-title"
          aria-describedby="update-notice-body"
          onKeyDown={(e) => {
            if (e.key === 'Escape' && close) {
              e.stopPropagation();
              close();
            }
          }}
          className="fixed bottom-4 start-4 z-[var(--z-toast)] flex max-h-[calc(100vh-var(--titlebar-h)-2rem)] w-[22rem] max-w-[calc(100vw-2rem)] flex-col overflow-hidden rounded-xl border border-border bg-popover shadow-xl"
          initial={{ opacity: 0, y: 12 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: 8 }}
          transition={{ duration: 0.2, ease: 'easeOut' }}
        >
          {/* Header: icon, title, "old → new", and the × */}
          <div className="flex shrink-0 items-start gap-2.5 px-3.5 pb-2 pt-3">
            <span
              aria-hidden
              className={cn(
                'mt-0.5 inline-flex size-7 shrink-0 items-center justify-center rounded-[8px]',
                manual ? 'bg-warning/15' : failed && !installing ? 'bg-danger/15' : 'bg-primary/15',
              )}
            >
              {installing ? (
                <Spinner className="size-[14px] text-primary" />
              ) : (
                <Icon
                  name={
                    manual
                      ? 'shield'
                      : failed
                        ? 'dismiss'
                        : state === 'downloaded'
                          ? 'check'
                          : required
                            ? 'shield'
                            : 'download'
                  }
                  size={14}
                  // Action needed, not a failure: warning, not danger.
                  className={cn(
                    manual ? 'text-warning' : failed ? 'text-danger' : 'text-primary',
                    state === 'downloading' && !failed && 'motion-safe:animate-[update-nudge_1.6s_ease-in-out_infinite]',
                  )}
                />
              )}
            </span>
            <div className="min-w-0 flex-1">
              <h2 id="update-notice-title" aria-live="polite" className="text-sm font-medium leading-5 text-foreground">
                {title}
              </h2>
              {!installing && pillVersion && <VersionPill current={current} next={pillVersion} />}
            </div>
            {close && (
              <IconButton size="xs" label={closeLabel} onClick={close} className="-me-1 -mt-0.5 shrink-0">
                <Icon name="dismiss" size={13} />
              </IconButton>
            )}
          </div>

          {/* Body */}
          <div className={cn('min-h-0 flex-1 overflow-y-auto px-3.5', installing || (downloading && !failed) ? 'pb-3.5' : 'pb-1')}>
            {installing ? (
              <>
                <div className="relative h-1 overflow-hidden rounded-full bg-surface-raised">
                  {/* Indeterminate slide; under prefers-reduced-motion the CSS pulse
                      is the static substitute (MotionConfig reducedMotion="user"). */}
                  <motion.div
                    className="absolute h-full w-2/5 rounded-full bg-primary motion-reduce:animate-pulse"
                    animate={{ left: ['-40%', '100%'] }}
                    transition={{ duration: 1.2, ease: 'easeInOut', repeat: Infinity }}
                  />
                </div>
                <p id="update-notice-body" aria-live="polite" className="mt-2 text-xs leading-relaxed text-text-secondary">
                  {t('update.installingBody')} {t('update.installTakes')}
                </p>
              </>
            ) : failed ? (
              <p id="update-notice-body" className="text-xs leading-relaxed text-text-secondary">
                {errorInfo?.text}
                {errorInfo?.detail && (
                  <span className="mt-1.5 block break-words font-mono text-2xs text-text-muted">
                    {t('update.errorDetail', { message: errorInfo.detail })}
                  </span>
                )}
                {/* "EnvKit will try again automatically" is untrue for a
                    signature rejection: no automatic retry runs then. */}
                {required && !manual && (
                  <span className="mt-1.5 block text-text-muted">{t('update.requiredErrorBody')}</span>
                )}
              </p>
            ) : state === 'downloaded' ? (
              <p id="update-notice-body" aria-live="polite" className="text-xs leading-relaxed text-text-secondary">
                {countdownRuns
                  ? t('update.requiredReadyBody', { seconds: countdown ?? REQUIRED_RESTART_SECONDS })
                  : t('update.readyBody')}
              </p>
            ) : downloading ? (
              <div>
                <div
                  className="h-1 w-full overflow-hidden rounded-full bg-surface-raised"
                  role="progressbar"
                  aria-label={t('update.downloadingTitle')}
                  aria-valuemin={0}
                  aria-valuemax={100}
                  aria-valuenow={Math.round(downloading.percent)}
                >
                  {/* Compositor-only scaleX fill; rtl:origin-right grows it from the reading edge. */}
                  <motion.div
                    className="h-full w-full origin-left rounded-full bg-primary rtl:origin-right"
                    initial={false}
                    animate={{ scaleX: Math.max(0.03, downloading.percent / 100) }}
                    transition={{ duration: 0.3, ease: 'easeOut' }}
                  />
                </div>
                <div
                  className="mt-1.5 flex items-center justify-between gap-3 text-2xs text-text-muted"
                  style={{ fontVariantNumeric: 'tabular-nums' }}
                >
                  <span dir="ltr" className="font-mono">
                    {Math.round(downloading.percent)}% · {fmtBytes(downloading.transferred)} / {fmtBytes(downloading.total)}
                    {downloading.bytesPerSecond > 0 && ` · ${fmtBytes(downloading.bytesPerSecond)}/s`}
                  </span>
                  <span id="update-notice-body">
                    {secondsLeft !== null ? t('update.remaining', { seconds: secondsLeft }) : ' '}
                  </span>
                </div>
              </div>
            ) : (
              <>
                <p id="update-notice-body" className="text-xs leading-relaxed text-text-secondary">
                  {required ? t('update.requiredBody') : t('update.body')}
                </p>
                {notes && (
                  <>
                    <button
                      type="button"
                      aria-expanded={notesOpen}
                      onClick={() => setNotesOpen((o) => !o)}
                      className="mt-1.5 inline-flex items-center gap-1 rounded-sm text-xs font-medium text-text-secondary underline-offset-2 hover:text-foreground hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/50"
                    >
                      {t('update.notesTitle')}
                      <Icon
                        name="chevronDown"
                        size={12}
                        className={cn('transition-transform', notesOpen && 'rotate-180')}
                      />
                    </button>
                    {notesOpen && <ReleaseNotes notes={notes} />}
                  </>
                )}
              </>
            )}
          </div>

          {/* Actions: one filled primary at most; installing and downloading have none. */}
          {!installing && !(downloading && !failed) && (
            <div className="flex shrink-0 flex-wrap items-center justify-end gap-2 px-3.5 pb-3 pt-2.5">
              {(state === 'available' || state === 'downloaded' || failed) && !required && (
                <Button size="sm" onClick={later}>
                  {t('update.later')}
                </Button>
              )}
              {releasePage && (
                <Button size="sm" onClick={openReleasePage}>
                  <Icon name="external" size={13} />
                  {t('update.downloadManually')}
                </Button>
              )}
              {failed && !manual && (
                <Button size="sm" variant="primary" onClick={retry}>
                  <Icon name="refresh" size={13} />
                  {t('update.retry')}
                </Button>
              )}
              {manual && (
                <Button size="sm" variant="primary" onClick={openInstaller}>
                  <Icon name="external" size={13} />
                  {t('update.manualDownload')}
                </Button>
              )}
              {state === 'available' && (
                <Button size="sm" variant="primary" onClick={download} busy={starting}>
                  <Icon name="download" size={13} />
                  {starting ? t('update.starting') : t('update.download')}
                </Button>
              )}
              {state === 'downloaded' && !failed && (
                <Button
                  size="sm"
                  variant="primary"
                  onClick={() => {
                    if (version) track('update.install_click', { from: current, to: version, required });
                    install();
                  }}
                >
                  <Icon name="check" size={13} />
                  {required ? t('update.restartNow') : t('update.install')}
                </Button>
              )}
            </div>
          )}
        </motion.section>
      )}
    </AnimatePresence>
  );
}
