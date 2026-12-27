import { useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate } from 'react-router-dom';
import { Empty, IconButton, Panel, SegmentedControl } from '@/components/ui/primitives';
import { LogEntryTable } from '@/components/logs/LogEntryTable';
import { LogFileMenu } from '@/components/logs/LogFileMenu';
import { Dropdown } from '@/components/ui/Dropdown';
import { Icon } from '@/components/Icon';
import { ConfirmModal } from '@/components/ConfirmModal';
import { AiAnswerModal, useAiAnswer } from '@/components/AiAnswerModal';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { getInitialTheme } from '@/lib/theme';
import { useSeenAfterVisit } from '@/lib/seen-feature';
import { useToast } from '@/lib/toast';
import { CombinedLogView, type CombinedCandidate } from '@/components/logs/CombinedLogView';
import { oncePerFile } from '@/lib/log-merge';
import { logLinkRoute } from '@shared/log-parse';
import { logCategoryOf as categoryOf, pickLogCategory, pickLogSource, siteLogCategories, siteRunsPhp } from '@/lib/site-log-tabs';
import { LogPathsSection } from './LogPathsSection';
import type { SiteDetail as SiteDetailData } from '@/lib/types';

type LogSource = Awaited<ReturnType<typeof envkit.logs.list>>[number];

/** How often the open tab re-lists sources, so new files (a daily log, a custom glob match) appear. */
const RELIST_MS = 15_000;

/** "shop.test storage/logs/x.log" → "storage/logs/x.log" (the hostname is the same on every row). */
function shortLabel(src: LogSource): string {
  const cut = src.label.indexOf(' ');
  const head = cut > 0 ? src.label.slice(0, cut) : '';
  return head.includes('.') && !/\.(log|txt)$/i.test(head) ? src.label.slice(cut + 1) : src.label;
}

/** Service logs worth showing next to a site's own: PHP errors and the web server's error logs. */
function isServiceCandidate(src: LogSource): boolean {
  if (src.size == null) return false;
  if (src.kind === 'php') return src.id.startsWith('php:') || src.id.startsWith('php-stderr:');
  if (['nginx', 'apache', 'caddy', 'frankenphp'].includes(src.kind)) return /error/i.test(src.label);
  return false;
}

/** `laravel:<site>:latest:<channel>` → `<channel>`. */
function channelOf(src: LogSource): string {
  return src.id.slice(src.id.lastIndexOf(':') + 1);
}

/** A logical source's name: its custom glob, or its Laravel channel. */
function channelOrPattern(src: LogSource): string {
  return src.pattern ?? channelOf(src);
}

/**
 * Inline log viewer with a per-category sub-tab strip and the entries table
 * (Logs viewer v2: levels, search, pages, expandable entries, live follow).
 */
export function OverviewLogs({
  name,
  detail,
  onSaved,
}: {
  name: string;
  /** For the custom log paths editor (#143); without it the editor isn't shown. */
  detail?: SiteDetailData;
  onSaved?: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const toast = useToast();
  const [confirmClear, setConfirmClear] = useState(false);
  // "Explain with AI" on the lines in view. New in 0.33.0-beta.54; remove the dot two releases later.
  const aiAnswer = useAiAnswer();
  const explainNew = useSeenAfterVisit('feat-ai-explain-logs');

  const [ownSources, setOwnSources] = useState<LogSource[]>([]);
  // Every source (service logs too) — the combined view can add PHP / web-server error logs.
  const [allSources, setAllSources] = useState<LogSource[]>([]);
  const navigate = useNavigate();
  const [cat, setCat] = useState<string>('');
  const [sourceId, setSourceId] = useState<string>('');
  // Which file the table read (a logical source's newest file).
  const [readFile, setReadFile] = useState('');
  const [reloadKey, setReloadKey] = useState(0);

  // Discover this site's log sources, and keep discovering while the tab is
  // visible (new daily files, new custom-glob matches); paused when hidden.
  const listSources = useCallback(async () => {
    try {
      const all = await envkit.logs.list();
      setAllSources(all);
      setOwnSources(all.filter((s) => (s.site === name || s.id.split(':').includes(name)) && categoryOf(s.kind) !== null));
    } catch {
      setOwnSources([]);
    }
  }, [name]);
  // A site that isn't served through PHP (Node dev server, proxy) has no
  // php_error.log of its own, so it gets no PHP-FPM tab.
  const framework = detail?.framework;
  const sources = useMemo(
    () => ownSources.filter((s) => s.kind !== 'php' || siteRunsPhp(framework)),
    [ownSources, framework],
  );
  useEffect(() => {
    void listSources();
    let timer: ReturnType<typeof setInterval> | null = null;
    const startPoll = () => {
      if (!timer) timer = setInterval(() => void listSources(), RELIST_MS);
    };
    const stopPoll = () => {
      if (timer) clearInterval(timer);
      timer = null;
    };
    const onVisibility = () => {
      if (document.hidden) stopPoll();
      else {
        void listSources();
        startPoll();
      }
    };
    if (!document.hidden) startPoll();
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      stopPoll();
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [listSources]);

  // Categories present, in display order. Combining needs at least two files to choose from.
  const cats = useMemo(
    () =>
      siteLogCategories(
        sources.map((s) => s.kind),
        { framework, combinable: sources.length + allSources.filter(isServiceCandidate).length >= 2 },
      ),
    [sources, allSources, framework],
  );

  const candidates = useMemo<CombinedCandidate[]>(
    () => [
      ...oncePerFile(sources).map(({ source: s, also }) => ({ id: s.id, also, short: s.logical ? t('logs.newestOf', { name: channelOrPattern(s) }) : shortLabel(s), label: s.label, group: 'site' as const, size: s.size ?? null })),
      ...allSources.filter(isServiceCandidate).map((s) => ({ id: s.id, short: s.label, label: s.label, group: 'service' as const, size: s.size ?? null })),
    ],
    [sources, allSources, t],
  );

  // Sources within the active category (for the secondary picker).
  const catSources = useMemo(
    () => sources.filter((s) => categoryOf(s.kind) === cat),
    [sources, cat],
  );

  // Default the active category + source once sources arrive / category changes.
  useEffect(() => {
    const next = pickLogCategory(cats, cat);
    if (next !== cat) setCat(next);
  }, [cats, cat]);

  useEffect(() => {
    if (catSources.length === 0) {
      setSourceId('');
      return;
    }
    const next = pickLogSource(catSources, sourceId);
    if (next !== sourceId) setSourceId(next);
  }, [catSources, sourceId]);

  const reload = useCallback(() => setReloadKey((k) => k + 1), []);

  // Clear every log this site owns (app, php-fpm, queue, scheduler, dev, server).
  // Per-source clear skips any log whose service is running, so this is safe.
  const clearSiteLogs = () =>
    runAction({
      key: `clear-site-logs-${name}`,
      label: t('siteDetail.overview.clearLogs'),
      successToast: false,
      run: async () => {
        let failed = 0;
        // A logical source's file is also listed on its own — clear it once.
        // Custom files (#143) are the user's own; they're cleared one by one, not by this sweep.
        const own = sources.filter((s) => !s.logical && s.kind !== 'custom');
        for (const s of own) {
          try {
            await envkit.logs.clear(s.id);
          } catch {
            // locked/running source — skip it, clear the rest, report it below
            failed++;
          }
        }
        reload();
        const total = own.length;
        if (failed === 0) toast.success(t('confirm.siteLogsCleared'));
        else if (failed === total) toast.error(t('confirm.siteLogsClearFailed'), { reported: false });
        else toast.error(t('confirm.siteLogsClearPartial', { cleared: total - failed, total, failed }), { reported: false });
      },
    });


  const activeSource = catSources.find((s) => s.id === sourceId);
  const sourceLabel = (s: LogSource) => (s.logical ? t('logs.newestOf', { name: channelOrPattern(s) }) : s.label);
  const combined = cat === 'combined';
  const activeLabel = activeSource ? sourceLabel(activeSource) : '';

  const header = (
    <div className="flex items-center gap-3 p-4">
      <span className="flex size-10 shrink-0 items-center justify-center rounded-xl bg-surface-raised text-text-secondary ring-1 ring-inset ring-border">
        <Icon name="log" size={18} />
      </span>
      <div className="min-w-0 flex-1">
        <h2 className="text-base font-semibold text-foreground">{t('siteDetail.logsTitle')}</h2>
        {activeLabel && (
          <p className="mt-0.5 truncate font-mono text-xs text-text-muted">
            {activeLabel}
            {activeSource?.logical && readFile && <span className="font-sans"> · {t('logs.followingNewest', { file: readFile })}</span>}
          </p>
        )}
      </div>
      {sourceId && !combined && (
        <div className="flex shrink-0 items-center gap-1">
          {activeSource && (
            <LogFileMenu
              src={activeSource}
              onChanged={() => {
                reload();
                void listSources();
              }}
            />
          )}
          <IconButton size="sm" label={t('siteDetail.overview.refresh')} title={t('siteDetail.overview.refresh')} onClick={reload}>
            <Icon name="refresh" size={14} />
          </IconButton>
          <IconButton size="sm" label={t('siteDetail.overview.clearLogs')} title={t('siteDetail.overview.clearLogs')} disabled={sources.length === 0} onClick={() => setConfirmClear(true)}>
            <Icon name="trash" size={14} />
          </IconButton>
          <IconButton
            busy={isBusy(`open-log-${sourceId}`)}
            size="sm"
            label={t('siteDetail.openLog')}
            title={t('siteDetail.openLog')}
            onClick={() =>
              runAction({
                key: `open-log-${sourceId}`,
                successToast: false,
                run: () => envkit.logs.open(sourceId, activeLabel, getInitialTheme()),
              })
            }
          >
            <Icon name="external" size={14} />
          </IconButton>
        </div>
      )}
      <ConfirmModal
        open={confirmClear}
        onClose={() => setConfirmClear(false)}
        onConfirm={() => void clearSiteLogs()}
        title={t('confirm.siteLogsClearTitle')}
        message={t('confirm.siteLogsClearBody')}
        confirmLabel={t('siteDetail.overview.clearLogs')}
      />
    </div>
  );

  const editor = detail ? (
    <LogPathsSection
      name={name}
      detail={detail}
      sources={sources.filter((s) => s.kind === 'custom')}
      onSaved={async () => {
        await onSaved?.();
        await listSources();
      }}
    />
  ) : null;

  if (cats.length === 0) {
    return (
      <div className="flex flex-col gap-5">
        <Panel flush>
          {header}
          <Empty className="rounded-none border-0 border-t border-solid border-border/60 py-10">{t('siteDetail.noLogs')}</Empty>
        </Panel>
        {editor}
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-5">
      <Panel flush>
        {header}

        {/* Which log · which file · search · how much */}
        <div className="flex flex-wrap items-center gap-2 border-t border-border/60 px-4 py-3">
          <SegmentedControl
            aria-label={t('siteDetail.logsTitle')}
            value={cat}
            onChange={setCat}
            options={cats.map((c) => ({ value: c, label: t(`siteDetail.overview.logCat.${c}`) }))}
          />
          {!combined && catSources.length > 1 && (
            <Dropdown
              controlSize="sm"
              value={sourceId}
              ariaLabel={t('siteDetail.overview.logSource')}
              className="w-48 shrink-0"
              options={catSources.map((s) => ({ value: s.id, label: sourceLabel(s) }))}
              onChange={(v) => setSourceId(v)}
            />
          )}
        </div>

        {combined && <CombinedLogView site={name} candidates={candidates} />}

        {!combined && sourceId && (
          <LogEntryTable
            sourceId={sourceId}
            label={readFile || (activeSource ? shortLabel(activeSource) : '')}
            heightClass="h-[min(64vh,36rem)] border-t border-border/60"
            reloadKey={reloadKey}
            onMeta={(m) => setReadFile(m?.file ?? '')}
            onOpenLink={(l) => navigate(logLinkRoute(l))}
            explain={{
              busy: aiAnswer.busy,
              isNew: !explainNew.seen,
              onExplain: (text) => {
                explainNew.markSeen();
                const source = readFile || (activeSource ? shortLabel(activeSource) : sourceId);
                void aiAnswer.ask(() => envkit.site.explainLogs(name, source, text));
              },
            }}
          />
        )}
      </Panel>
      {editor}
      <AiAnswerModal state={aiAnswer.state} onClose={aiAnswer.close} />
    </div>
  );
}
