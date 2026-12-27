/**
 * Site Sleep — the Dashboard's quiet suggestion card and its Review dialog.
 *
 * Shown only when at least one site qualifies (shared/site-sleep-rules.ts →
 * qualifiesForSuggestion, via lib/sleep-suggestion.ts) and "Not now" hasn't
 * snoozed it. A suggestion, never an alarm: muted surface, no warning colours,
 * one primary action. Nothing sleeps without the user confirming in the dialog.
 */
import { memo, useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Modal } from '@/components/ui/Modal';
import { Button, Checkbox } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { formatBytes, relativeFrom, useSitesUsage, type SitesUsage } from '@/lib/site-usage';
import {
  finishSleepRun,
  keepSuggestionMounted,
  pickSuggestions,
  readSnooze,
  shouldPollForSuggestion,
  snooze,
} from '@/lib/sleep-suggestion';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { SLEEP_SUGGEST_DAYS_DEFAULT, clampSleepSuggestDays } from '@shared/site-sleep-rules';

function safeStorage(): Storage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

const noStorage = { getItem: () => null, setItem: () => undefined };

/**
 * Mount once on the Dashboard. The usage poller (a process probe in main,
 * PowerShell on Windows) lives in the inner component, which only mounts while
 * the cheap preconditions hold: not snoozed, and some site could qualify.
 */
export const SleepSuggestion = memo(function SleepSuggestion() {
  const { status } = useStore();
  const [snoozedUntil, setSnoozedUntil] = useState<string | null>(() => readSnooze(safeStorage() ?? noStorage));
  // True while the review dialog is open or sleeping: the gate is frozen open
  // then, so sleeping the last qualifying site can't unmount the dialog mid-run.
  const [reviewOpen, setReviewOpen] = useState(false);
  const sites = status?.sites;
  const poll = useMemo(() => shouldPollForSuggestion(sites, snoozedUntil, new Date()), [sites, snoozedUntil]);
  if (!keepSuggestionMounted(poll, reviewOpen) || !sites) return null;
  return (
    <SleepSuggestionCard
      sites={sites}
      snoozedUntil={snoozedUntil}
      onSnooze={setSnoozedUntil}
      onReviewOpenChange={setReviewOpen}
    />
  );
});

type StoreSites = NonNullable<ReturnType<typeof useStore>['status']>['sites'];

function SleepSuggestionCard({
  sites,
  snoozedUntil,
  onSnooze,
  onReviewOpenChange,
}: {
  sites: StoreSites;
  snoozedUntil: string | null;
  onSnooze: (until: string) => void;
  /** Tells the gate above to stay open while the dialog is up (or a run is in progress). */
  onReviewOpenChange: (open: boolean) => void;
}) {
  const { t } = useTranslation();
  const { config } = useStore();
  const [usageKey, setUsageKey] = useState(0);
  const usage = useSitesUsage(usageKey);
  const [reviewing, setReviewing] = useState<string[] | null>(null);
  // The dialog keeps `reviewing` set until the sleep loop finishes and closes
  // it explicitly, so this also covers a run in progress.
  const reviewOpen = reviewing !== null;
  useEffect(() => {
    onReviewOpenChange(reviewOpen);
  }, [reviewOpen, onReviewOpenChange]);
  useEffect(() => () => onReviewOpenChange(false), [onReviewOpenChange]);

  const days = clampSleepSuggestDays(config?.general?.sleep_suggest_days) ?? SLEEP_SUGGEST_DAYS_DEFAULT;

  const suggestion = useMemo(
    () => (usage ? pickSuggestions(sites, usage, new Date(), days, snoozedUntil) : null),
    [usage, sites, days, snoozedUntil],
  );

  const closeReview = useCallback(() => setReviewing(null), []);

  // The dialog stays up (with its frozen list) even if a poll drops the card.
  const showCard = suggestion !== null && suggestion.sites.length > 0;
  if (!showCard && reviewing === null) return null;

  return (
    <>
      {showCard && (
        <section
          aria-label={t('dashboard.sleepSuggest.title')}
          className="flex items-center gap-4 rounded-xl border border-border bg-surface/40 px-4 py-3"
        >
          <Icon name="moon" size={16} className="shrink-0 text-text-muted" />
          <p className="min-w-0 flex-1 text-sm text-text-secondary">
            {t('dashboard.sleepSuggest.summary', {
              count: suggestion.sites.length,
              days,
              size: formatBytes(suggestion.totalBytes),
            })}
          </p>
          <div className="flex shrink-0 items-center gap-2">
            <Button
              size="sm"
              variant="ghost"
              onClick={() => onSnooze(snooze(new Date(), safeStorage() ?? noStorage))}
            >
              {t('dashboard.sleepSuggest.notNow')}
            </Button>
            <Button size="sm" variant="primary" onClick={() => setReviewing([...suggestion.sites])}>
              {t('dashboard.sleepSuggest.review')}
            </Button>
          </div>
        </section>
      )}
      <SleepReviewModal
        names={reviewing}
        usage={usage}
        onClose={closeReview}
        onRemove={(name) => setReviewing((prev) => (prev ? prev.filter((n) => n !== name) : prev))}
        onSlept={() => setUsageKey((k) => k + 1)}
      />
    </>
  );
}

function SleepReviewModal({
  names,
  usage,
  onClose,
  onRemove,
  onSlept,
}: {
  /** The sites under review (frozen when the dialog opened), or null when closed. */
  names: string[] | null;
  usage: SitesUsage | null;
  onClose: () => void;
  onRemove: (name: string) => void;
  onSlept: () => void;
}) {
  const { t, i18n } = useTranslation();
  const { runAction } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  // Names the user UNchecked: everything starts checked, and a row that
  // disappears never lingers in the selection.
  const [unchecked, setUnchecked] = useState<ReadonlySet<string>>(new Set());
  const [progress, setProgress] = useState<{ current: number; total: number } | null>(null);
  const [neverBusy, setNeverBusy] = useState<string | null>(null);

  const rows = names ?? [];
  const selected = rows.filter((n) => !unchecked.has(n));
  const running = progress !== null;
  const now = new Date();
  const lng = i18n.language || 'en';

  const close = () => {
    if (running) return;
    setUnchecked(new Set());
    onClose();
  };

  const toggle = (name: string, on: boolean) =>
    setUnchecked((prev) => {
      const next = new Set(prev);
      if (on) next.delete(name);
      else next.add(name);
      return next;
    });

  const neverForSite = async (name: string) => {
    setNeverBusy(name);
    const ok = await runAction({
      key: `sleep-suggest-never-${name}`,
      successToast: false,
      run: async () => {
        await envkit.sitesActions.setSleepSuggest(name, false);
        return true;
      },
    });
    setNeverBusy(null);
    if (ok !== true) return;
    onRemove(name);
    if (rows.length <= 1) close();
    void refresh();
  };

  const sleepSelected = async () => {
    const targets = [...selected];
    if (targets.length === 0) return;
    let slept = 0;
    // One at a time through runAction: each failure gets its own toast and
    // never stops the rest.
    for (let i = 0; i < targets.length; i += 1) {
      const name = targets[i];
      setProgress({ current: i + 1, total: targets.length });
      const ok = await runAction({
        key: `sleep-suggest-${name}`,
        label: name,
        startToast: false,
        successToast: false,
        run: async () => {
          await envkit.sitesActions.sleep(name);
          return true;
        },
      });
      if (ok === true) slept += 1;
    }
    // release runs in a finally: a stuck progress would disable Cancel and keep
    // the gate frozen open with no way to close the dialog.
    await finishSleepRun({
      onSlept,
      // Through runAction so a failed refresh gets the usual error toast.
      refresh: () =>
        runAction({
          key: 'sleep-suggest-refresh',
          successToast: false,
          run: refresh,
        }),
      announce: () => {
        if (slept > 0) toast.success(t('dashboard.sleepSuggest.slept', { count: slept }));
      },
      release: () => {
        setProgress(null);
        setUnchecked(new Set());
        onClose();
      },
    }).catch(() => undefined);
  };

  return (
    <Modal
      open={names !== null && rows.length > 0}
      onClose={close}
      title={t('dashboard.sleepSuggest.title')}
      className="max-w-lg"
    >
      <p className="text-sm text-text-secondary">{t('dashboard.sleepSuggest.intro')}</p>
      <ul className="mt-4 flex max-h-80 flex-col overflow-y-auto rounded-lg border border-border">
        {rows.map((name) => {
          const report = usage?.[name];
          const when = report?.lastVisit ? relativeFrom(report.lastVisit, now, lng) : null;
          const checkboxId = `sleep-suggest-${name}`;
          return (
            <li
              key={name}
              className="flex items-center gap-3 border-b border-border/60 px-3 py-2.5 last:border-0"
            >
              <Checkbox
                id={checkboxId}
                checked={!unchecked.has(name)}
                disabled={running}
                onChange={(e) => toggle(name, e.target.checked)}
              />
              <label htmlFor={checkboxId} className="min-w-0 flex-1 cursor-pointer">
                <span className="block truncate text-sm font-medium text-foreground">{name}</span>
                {report && when && (
                  <span className="block truncate text-xs text-text-muted">
                    {t('dashboard.sleepSuggest.meta', { size: formatBytes(report.rssBytes), when })}
                  </span>
                )}
              </label>
              <Button
                variant="link"
                size="sm"
                disabled={running || neverBusy !== null}
                onClick={() => void neverForSite(name)}
                // min-h/min-w + padding: a ≥24×24 px target (WCAG 2.2 2.5.8).
                className="min-h-6 min-w-6 px-1.5 py-1 text-xs font-medium"
              >
                {t('dashboard.sleepSuggest.never')}
              </Button>
            </li>
          );
        })}
      </ul>
      <div className="mt-6 flex flex-wrap items-center justify-end gap-2">
        {progress && (
          <span role="status" aria-live="polite" className="me-auto min-w-0 truncate text-xs text-text-muted">
            {t('dashboard.sleepSuggest.progress', progress)}
          </span>
        )}
        <Button variant="ghost" onClick={close} disabled={running}>
          {t('common.cancel')}
        </Button>
        <Button
          variant="primary"
          busy={running}
          disabled={running || selected.length === 0}
          onClick={() => void sleepSelected()}
        >
          {t('dashboard.sleepSuggest.sleepSelected', { count: selected.length })}
        </Button>
      </div>
    </Modal>
  );
}
