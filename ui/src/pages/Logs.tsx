import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useLocation, useNavigate } from 'react-router-dom';
import { Badge, Button, Empty, IconButton, Panel, SearchInput } from '@/components/ui/primitives';
import { ConfirmModal } from '@/components/ConfirmModal';
import { ServiceLogo, ServiceLogoTile } from '@/components/ServiceLogo';
import { formatBytes } from '@/lib/log-lines';
import { LogEntryTable } from '@/components/logs/LogEntryTable';
import { LogFileMenu } from '@/components/logs/LogFileMenu';
import { useSlidingIndicator } from '@/lib/use-sliding-indicator';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { LOG_KIND_LABELS, LOG_PAGE_EXCLUDED_KINDS, LOG_PAGE_KIND_ORDER } from '@/lib/constants';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';
import { prettifyError } from '@/lib/pretty-error';
import { LoadFailed } from '@/components/ui/LoadFailed';
import { useVisibilityPausedInterval } from '@/lib/use-visibility-paused-interval';
import { useTheme } from '@/lib/theme';
import { cn } from '@/lib/utils';
import type { LogSource } from '@/lib/types';
import { decodeLogLink, logLinkRoute, type LogLink } from '@shared/log-parse';

function isGlobal(src: LogSource): boolean {
  return Boolean(src.kind) && !LOG_PAGE_EXCLUDED_KINDS.has(src.kind);
}

/**
 * Log labels read "<owner> <file>" (e.g. "Nginx 1.26.2 error.log",
 * "shop.test php_error.log"). Split off the trailing file name so the list can
 * lead with the file and keep the owner/version quieter.
 */
function splitLabel(label: string): { file: string; owner: string } {
  const cut = label.lastIndexOf(' ');
  if (cut < 0) return { file: label, owner: '' };
  const tail = label.slice(cut + 1);
  return /\.[a-z0-9]+$/i.test(tail) ? { file: tail, owner: label.slice(0, cut) } : { file: label, owner: '' };
}

/** "12.4 KB" for the list; empty files read "empty". */
const formatSize = formatBytes;

/** Site logs (owner is a hostname like shop.test) fold into their own subgroup. */
const isSiteLog = (owner: string) => /^[a-z0-9-]+(?:\.[a-z0-9-]+)+$/i.test(owner) && !/^\d/.test(owner);

export function Logs() {
  const { t, i18n } = useTranslation();
  const { runAction, isBusy } = useAction();
  const toast = useToast();
  const { theme } = useTheme();
  const location = useLocation();
  const navigate = useNavigate();
  // Every source (a deep link may point at a site log, which this list doesn't show).
  const [allSources, setAllSources] = useState<LogSource[]>([]);
  const sources = useMemo(() => allSources.filter(isGlobal), [allSources]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [anchor, setAnchor] = useState<number | null>(null);
  const [reloadKey, setReloadKey] = useState(0);
  const [confirmingClearAll, setConfirmingClearAll] = useState(false);
  // Categories (log kinds) the user has collapsed in the sidebar.
  const [collapsedKinds, setCollapsedKinds] = useState<Set<string>>(new Set());
  const [sourceQuery, setSourceQuery] = useState('');
  const listRef = useRef<HTMLDivElement>(null);

  // Why the list could not be read at all (shown instead of a wrong "No log files").
  const [loadError, setLoadError] = useState<string | null>(null);
  const loadSources = useCallback(async () => {
    try {
      const all = (await envkit.logs.list()) as LogSource[];
      setAllSources(all);
      setLoadError(null);
      return all;
    } catch (err) {
      setLoadError(prettifyError(err));
      return null;
    }
  }, []);
  // Sizes change and new files appear while the page is open: re-read the list while the
  // window is visible (paused when hidden, like every other poll).
  useVisibilityPausedInterval(() => void loadSources(), 10_000);

  // `/logs?source=<id>&at=<offset>`: a link to one entry (Copy link, a whole-file search hit).
  const link = useMemo(() => decodeLogLink(location.search), [location.search]);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      const all = await loadSources();
      if (cancelled || !all) return;
      if (link) return; // the link effect below picks the source
      const global = all.filter(isGlobal);
      const first = global.find((src) => src.size) ?? global.find((src) => src.size != null) ?? global[0];
      setActiveId((cur) => cur ?? first?.id ?? null);
    })();
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (!link) return;
    setActiveId(link.source);
    setAnchor(link.offset);
  }, [link]);

  const openLink = useCallback((l: LogLink) => navigate(logLinkRoute(l)), [navigate]);

  const select = (id: string) => {
    if (link) navigate('/logs', { replace: true });
    setAnchor(null);
    setActiveId(id);
  };

  const [openSites, setOpenSites] = useState<Set<string>>(new Set());
  const byKind = new Map<string, LogSource[]>();
  // A source whose file doesn't exist yet (a site that never wrote a PHP error)
  // is noise in this list; it shows up once the file appears.
  for (const src of sources.filter((x) => x.size !== null || x.id === activeId)) {
    const kind = src.kind || 'other';
    if (!byKind.has(kind)) byKind.set(kind, []);
    byKind.get(kind)!.push(src);
  }
  const kinds = [
    ...LOG_PAGE_KIND_ORDER.filter((k) => byKind.has(k)),
    ...[...byKind.keys()].filter((k) => !LOG_PAGE_KIND_ORDER.includes(k)),
  ];

  // Clear EVERY log (all services + all project logs) in one go. Custom files are skipped (#143).
  const clearAllLogs = () => {
    runAction({
      key: 'logs-clear-all',
      successToast: false,
      run: async () => {
        const r = await envkit.logs.clearAll();
        setReloadKey((k) => k + 1);
        void loadSources();
        toast.success(
          r.skipped > 0
            ? t('logs.clearedAllSkipped', { cleared: r.cleared, skipped: r.skipped })
            : t('logs.clearedAll', { cleared: r.cleared }),
        );
      },
    });
  };

  const onFileChanged = (id: string, what: 'cleared' | 'deleted') => {
    void loadSources();
    if (id === activeId) setReloadKey((k) => k + 1);
    if (what === 'deleted' && id === activeId) {
      const next = sources.find((src) => src.id !== id && src.size != null);
      setActiveId(next?.id ?? null);
    }
  };

  const activeSource = allSources.find((src) => src.id === activeId);
  const activeLabel = activeSource?.label ?? t('logs.viewerTitle');
  const active = splitLabel(activeLabel);
  const sq = sourceQuery.trim().toLowerCase();
  const pill = useSlidingIndicator(listRef, '[aria-current="true"]', [activeId, sources, collapsedKinds, sq, openSites]);
  const dateFmt = useMemo(() => new Intl.DateTimeFormat(i18n.language, { dateStyle: 'medium', timeStyle: 'short' }), [i18n.language]);

  return (
    <div className="grid h-full grid-cols-1 gap-5 md:grid-cols-[16rem_minmax(0,1fr)]">
      {/* Sources: every service log, grouped by service. */}
      <aside className="-mx-1 flex min-h-0 flex-col gap-3 overflow-y-auto px-1 pt-1">
        <SearchInput
          // The list below scrolls in this column: without it the box is what gives way.
          wrapperClassName="shrink-0"
          value={sourceQuery}
          onChange={(e) => {
          const pasted = decodeLogLink(e.target.value);
          if (pasted) {
          setSourceQuery('');
          openLink(pasted);
          return;
          }
          setSourceQuery(e.target.value);
          }}
          placeholder={t('logs.findLog')}
          aria-label={t('logs.findLog')}
        />
        {loadError && sources.length === 0 ? (
          <LoadFailed error={loadError} onRetry={() => void loadSources()} />
        ) : sources.length === 0 ? (
          <Empty>{t('logs.noFiles')}</Empty>
        ) : (
          <div ref={listRef} className="relative isolate flex flex-col gap-3">
            {pill && <span aria-hidden style={pill} className="rounded-lg bg-surface shadow-sm" />}
            {kinds.map((kind) => {
              const isCollapsed = collapsedKinds.has(kind) && !sq;
              const items = byKind.get(kind)!.filter((src) => !sq || src.label.toLowerCase().includes(sq));
              if (items.length === 0) return null;
              return (
                <div key={kind} className="flex flex-col gap-0.5">
                  <button
                    type="button"
                    onClick={() =>
                      setCollapsedKinds((prev) => {
                        const next = new Set(prev);
                        if (next.has(kind)) next.delete(kind);
                        else next.add(kind);
                        return next;
                      })
                    }
                    aria-expanded={!isCollapsed}
                    className="flex w-full items-center gap-2 rounded-md px-2 py-1 text-xs font-medium text-text-muted transition-colors hover:text-text-secondary"
                  >
                    <ServiceLogo id={kind} size={14} />
                    <span className="truncate">{LOG_KIND_LABELS[kind] ?? kind}</span>
                    <Badge tone="muted" count className="ms-auto">{items.length}</Badge>
                    <Icon name="chevronDown" size={12} className={cn('shrink-0 transition-transform', isCollapsed && '-rotate-90 rtl:rotate-90')} aria-hidden />
                  </button>
                  {!isCollapsed && (() => {
                    const own = items.filter((src) => !isSiteLog(splitLabel(src.label).owner));
                    const sites = items.filter((src) => isSiteLog(splitLabel(src.label).owner));
                    const sitesOpen = openSites.has(kind) || Boolean(sq) || sites.some((src) => src.id === activeId);
                    const row = (src: LogSource, nested = false) => {
                      const { file, owner } = splitLabel(src.label);
                      const isActive = src.id === activeId;
                      const modified = src.mtime ? t('logs.v2.modified', { time: dateFmt.format(new Date(src.mtime)) }) : '';
                      return (
                        <div
                          key={src.id}
                          aria-current={isActive ? 'true' : undefined}
                          className={cn(
                            'group relative flex w-full min-w-0 items-center rounded-lg transition-colors',
                            isActive ? 'text-foreground' : 'text-text-secondary hover:bg-surface/60 hover:text-foreground',
                          )}
                        >
                          <button
                            type="button"
                            onClick={() => select(src.id)}
                            title={modified ? `${src.label}\n${modified}` : src.label}
                            className={cn(
                              'flex min-w-0 flex-1 items-center gap-2 rounded-lg py-1.5 pe-1 text-start focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60',
                              nested ? 'ps-5' : 'ps-2.5',
                            )}
                          >
                            <span className="flex min-w-0 flex-1 flex-col">
                              {nested ? (
                                <span className="truncate text-xs"><bdi>{owner}</bdi></span>
                              ) : (
                                <>
                                  <span dir="ltr" className="truncate text-start rtl:text-right font-mono text-xs">{file}</span>
                                  {owner && <span className="truncate text-2xs text-text-muted"><bdi>{owner}</bdi></span>}
                                </>
                              )}
                            </span>
                            {src.size != null && (
                              <span dir={src.size === 0 ? undefined : 'ltr'} className={"shrink-0 text-2xs tabular-nums text-text-muted"}>
                                {src.size === 0 ? t('logs.emptyShort') : formatSize(src.size)}
                              </span>
                            )}
                          </button>
                          <LogFileMenu
                            src={src}
                            onChanged={(what) => onFileChanged(src.id, what)}
                            className={cn('me-1 shrink-0 transition-opacity', !isActive && 'opacity-0 focus-within:opacity-100 group-hover:opacity-100')}
                          />
                        </div>
                      );
                    };
                    return (
                      <>
                        {own.map((src) => row(src))}
                        {sites.length > 0 && (
                          <>
                            <button
                              type="button"
                              aria-expanded={sitesOpen}
                              onClick={() =>
                                setOpenSites((prev) => {
                                  const next = new Set(prev);
                                  if (next.has(kind)) next.delete(kind);
                                  else next.add(kind);
                                  return next;
                                })
                              }
                              className="relative flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-start text-xs text-text-secondary transition-colors hover:bg-surface/60 hover:text-foreground"
                            >
                              <Icon name="navSites" size={13} className="shrink-0 text-text-muted" aria-hidden />
                              <span className="flex-1 truncate">{t('logs.siteLogs')}</span>
                              <Badge tone="muted" count>{sites.length}</Badge>
                              <Icon name="chevronDown" size={12} className={cn('shrink-0 text-text-muted transition-transform', !sitesOpen && '-rotate-90 rtl:rotate-90')} aria-hidden />
                            </button>
                            {sitesOpen && sites.map((src) => row(src, true))}
                          </>
                        )}
                      </>
                    );
                  })()}
                </div>
              );
            })}
          </div>
        )}
        {sources.length > 0 && (
          <Button
            variant="danger"
            size="sm"
            onClick={() => setConfirmingClearAll(true)}
            disabled={isBusy('logs-clear-all')}
            className="mt-auto justify-start"
          >
            <Icon name="clear" size={13} aria-hidden />
            {t('logs.clearAll')}
          </Button>
        )}
        <p className="px-2 pb-2 text-2xs leading-relaxed text-text-muted">{t('logs.intro')}</p>
      </aside>

      {/* Viewer */}
      <Panel flush className="flex min-h-0 flex-col">
        <header className="flex min-w-0 items-center gap-3 border-b border-border/60 px-4 py-3">
          {activeSource ? <ServiceLogoTile id={activeSource.kind} size={34} /> : <Icon name="log" size={18} className="text-text-muted" />}
          <div className="flex min-w-0 flex-1 flex-col">
            <h3 dir="ltr" className="truncate text-start rtl:text-right font-mono text-sm font-semibold text-foreground" title={activeSource?.path ?? activeLabel}>
              {activeId ? active.file : t('logs.viewerTitle')}
            </h3>
            {activeId && active.owner && <span className="truncate text-xs text-text-muted"><bdi>{active.owner}</bdi></span>}
          </div>
          <div className="flex shrink-0 items-center gap-1">
            {activeSource && <LogFileMenu src={activeSource} onChanged={(what) => onFileChanged(activeSource.id, what)} />}
            <IconButton
              size="sm"
              disabled={!activeId}
              onClick={() =>
                activeId &&
                runAction({ key: `log-popout-${activeId}`, successToast: false, run: () => envkit.logs.open(activeId, activeLabel, theme) })
              }
              label={t('logs.openInWindow')}
            >
              <Icon name="external" size={14} />
            </IconButton>
          </div>
        </header>

        {activeId ? (
          <LogEntryTable
            sourceId={activeId}
            label={active.file}
            anchor={anchor}
            onOpenLink={openLink}
            reloadKey={reloadKey}
          />
        ) : (
          <div className="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center">
            <span className="flex size-11 items-center justify-center rounded-xl bg-surface-raised/60 ring-1 ring-inset ring-border">
              <Icon name="log" size={18} className="text-text-muted" aria-hidden />
            </span>
            <p className="max-w-xs text-sm text-text-secondary">{t('logs.selectPrompt')}</p>
          </div>
        )}
      </Panel>

      <ConfirmModal
        open={confirmingClearAll}
        onClose={() => setConfirmingClearAll(false)}
        onConfirm={clearAllLogs}
        title={t('confirm.logsClearAllTitle')}
        message={t('confirm.logsClearAllBody')}
        confirmLabel={t('logs.clearAll')}
      />
    </div>
  );
}
