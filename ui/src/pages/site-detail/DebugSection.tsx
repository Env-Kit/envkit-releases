import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Badge, Button, Callout, Empty, Hint, SearchInput, Section, Spinner, Toggle, StatusPill } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { Tabs, tabPanelProps } from '@/components/ui/Tabs';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { track } from '@/lib/analytics';
import { useToast } from '@/lib/toast';
import { fmtTime, htmlToText, sanitizeDumpHtml } from '@/lib/dump-html';
import { newestFirst, pauseControl } from '@/lib/stream-view';
import type { DebugEvent, DebugEventType, DebugStatus, DumpsStatus } from '@shared/ipc';
import { CopyButton } from '@/components/ui/CopyButton';

const TYPES: DebugEventType[] = ['dump', 'query', 'job', 'view', 'mail', 'cache', 'event', 'http'];
const MAX_ROWS = 500;

interface DebugGroup {
  key: string;
  /** Request line ("GET /orders/42") or null for CLI-worker / un-tagged events. */
  request: string | null;
  worker: boolean;
  events: DebugEvent[];
}

/** Group events by requestId, keeping the input order (newest first), for the request headers. */
function groupByRequest(events: DebugEvent[]): DebugGroup[] {
  const groups: DebugGroup[] = [];
  const byKey = new Map<string, DebugGroup>();
  for (const e of events) {
    const key = e.requestId ?? `id:${e.id}`;
    let g = byKey.get(key);
    if (!g) {
      g = { key, request: e.request ?? null, worker: !!e.worker, events: [] };
      byKey.set(key, g);
      groups.push(g);
    }
    g.events.push(e);
  }
  return groups;
}

/** Searchable text for an event. */
function eventText(e: DebugEvent): string {
  const parts = [e.type, e.label, e.source?.file ?? ''];
  if (e.html) parts.push(htmlToText(e.html));
  if (e.data) parts.push(JSON.stringify(e.data));
  return parts.join(' ').toLowerCase();
}

export function DebugSection({ name }: { name: string }) {
  const { t } = useTranslation();
  const toast = useToast();
  const { runAction } = useAction();

  const [status, setStatus] = useState<DebugStatus | null>(null);
  const [dumps, setDumps] = useState<DumpsStatus | null>(null);
  const [events, setEvents] = useState<DebugEvent[]>([]);

  useEffect(() => {
    track('debug.open', {});
  }, []);
  const [branches, setBranches] = useState<string[]>([]);
  const [branch, setBranch] = useState<string>('');
  const [activeType, setActiveType] = useState<DebugEventType>('dump');
  const [search, setSearch] = useState('');
  const [paused, setPaused] = useState(false);
  const [autoScroll, setAutoScroll] = useState(true);
  const [busy, setBusy] = useState(false);
  const listRef = useRef<HTMLDivElement>(null);
  const pausedRef = useRef(false);
  pausedRef.current = paused;

  const refreshStatus = useCallback(async () => {
    try {
      setStatus(await envkit.debug.status(name));
      setBranches(await envkit.debug.branches(name));
    } catch {
      /* keep last good */
    }
  }, [name]);

  const refreshDumps = useCallback(async () => {
    try {
      setDumps(await envkit.dumps.status());
    } catch {
      /* keep last good */
    }
  }, []);

  const reloadEvents = useCallback(async () => {
    try {
      setEvents(await envkit.debug.tail(name, { branch: branch || undefined, limit: MAX_ROWS }));
    } catch {
      /* ignore */
    }
  }, [name, branch]);

  useEffect(() => {
    void refreshStatus();
    void refreshDumps();
  }, [refreshStatus, refreshDumps]);
  useEffect(() => {
    void reloadEvents();
  }, [reloadEvents]);

  // Live stream — only while mounted AND visible (CPU discipline), and not paused.
  useEffect(() => {
    let unsub: (() => void) | null = null;
    const start = () => {
      if (unsub) return;
      unsub = envkit.debug.onEvent((event) => {
        if (event.site !== name) return;
        if (branch && event.branch !== branch) return;
        if (pausedRef.current) return; // frozen view; resume reloads the tail
        setEvents((prev) => {
          const i = prev.findIndex((e) => e.id === event.id);
          if (i >= 0) {
            const next = prev.slice();
            next[i] = event; // retro-flag re-broadcast
            return next;
          }
          const next = [...prev, event];
          return next.length > MAX_ROWS ? next.slice(-MAX_ROWS) : next;
        });
      });
    };
    const stop = () => {
      unsub?.();
      unsub = null;
    };
    const onVisibility = () => {
      if (document.hidden) stop();
      else {
        start();
        if (!pausedRef.current) void reloadEvents();
      }
    };
    if (!document.hidden) start();
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      document.removeEventListener('visibilitychange', onVisibility);
      stop();
    };
  }, [name, branch, reloadEvents]);

  const counts = useMemo(() => {
    const m = new Map<DebugEventType, number>();
    for (const e of events) m.set(e.type, (m.get(e.type) ?? 0) + 1);
    return m;
  }, [events]);

  const visible = useMemo(() => {
    const q = search.trim().toLowerCase();
    return newestFirst(events).filter(
      (e) => e.type === activeType && (!q || eventText(e).includes(q)),
    );
  }, [events, activeType, search]);

  // Group the visible events by request so each request's signals share a header
  // (e.g. "GET /orders/42 — 2 query"), newest first like the Dumps page. CLI worker events
  // (no request line) group under their own bucket.
  const groups = useMemo(() => groupByRequest(visible), [visible]);

  // Newest is on top: stay pinned there for new rows unless the user scrolled down (or paused).
  useEffect(() => {
    const el = listRef.current;
    if (el && autoScroll && !paused) el.scrollTop = 0;
  }, [visible, autoScroll, paused]);

  const onScroll = () => {
    const el = listRef.current;
    if (!el) return;
    const atTop = el.scrollTop < 24;
    if (atTop !== autoScroll) setAutoScroll(atTop);
  };

  const togglePause = () => {
    setPaused((p) => {
      const next = !p;
      if (!next) void reloadEvents(); // resuming → catch up
      return next;
    });
  };

  const simpleAction = (key: string, run: () => Promise<unknown>) =>
    runAction({ key: `${key}-${name}`, successToast: false, run });

  const setEnabled = (on: boolean) =>
    simpleAction('debug-enabled', async () => {
      setBusy(true);
      try {
        await envkit.debug.setEnabled(name, on);
        await refreshStatus();
      } finally {
        setBusy(false);
      }
    });

  const setSiteDumps = (on: boolean) =>
    simpleAction('dumps-site', async () => {
      setBusy(true);
      try {
        await envkit.dumps.setSite(name, on);
        await refreshDumps();
      } finally {
        setBusy(false);
      }
    });

  const installCollector = () =>
    runAction({
      key: `debug-install-${name}`,
      label: t('siteDetail.debug.setupCapture'),
      run: async () => {
        setBusy(true);
        try {
          await envkit.debug.installCollector(name);
          await refreshStatus();
          toast.success(t('siteDetail.debug.collectorInstalled'));
        } finally {
          setBusy(false);
        }
      },
    });

  const clear = () =>
    simpleAction('debug-clear', async () => {
      await envkit.debug.clear(name, branch || undefined);
      setEvents([]);
    });

  if (!status) {
    return (
      <div className="flex items-center gap-2 text-sm text-text-secondary">
        <Spinner /> {t('siteDetail.loading')}
      </div>
    );
  }

  const collectorInstalled = status.collector.installed;
  // Only PHP sites are listed by the Dumps page; others get no toggle here.
  const dumpsRow = dumps?.sites.find((s) => s.name === name) ?? null;

  return (
    <div className="flex flex-col gap-4">
      {/* Controls */}
      <Section
        title={
          <span className="flex items-center gap-2">
            {t('siteDetail.debug.title')}
            <StatusPill state={status.enabled ? 'running' : 'muted'}>
              {status.enabled ? t('siteDetail.debug.on') : t('siteDetail.debug.off')}
            </StatusPill>
          </span>
        }
        actions={
          <Toggle
            label={t('siteDetail.debug.enable')}
            checked={status.enabled}
            disabled={busy}
            onChange={(v) => void setEnabled(v)}
          />
        }
      >
        <Hint>{t('siteDetail.debug.description')}</Hint>
        {dumpsRow && (
          <div className="mt-3">
            <Toggle
              label={t('siteDetail.debug.dumps')}
              checked={dumpsRow.enabled}
              disabled={busy || dumps?.global === true || (dumpsRow.unavailable !== undefined && !dumpsRow.enabled)}
              onChange={(v) => void setSiteDumps(v)}
            />
            {dumpsRow.unavailable === 'custom_config' && (
              <Hint className="mt-1 text-xs">{t('dumps.customConfigNote')}</Hint>
            )}
          </div>
        )}

        {!collectorInstalled ? (
          <Callout
            tone="info"
            className="mt-4"
            actions={
              <Button size="sm" className="shrink-0" disabled={busy} onClick={() => void installCollector()}>
                {busy ? <Spinner /> : <Icon name="download" />}
                <span>{t('siteDetail.debug.setupCapture')}</span>
              </Button>
            }
          >
            {t('siteDetail.debug.collectorHint')}
          </Callout>
        ) : (
          <div className="mt-4 flex flex-wrap items-center gap-4">
            <Toggle
              label={t('siteDetail.debug.passthrough')}
              checked={status.passthrough}
              onChange={(v) => void simpleAction('debug-passthrough', async () => {
                await envkit.debug.setPassthrough(name, v);
                await refreshStatus();
              })}
            />
            <Toggle
              label={t('siteDetail.debug.captureWorkers')}
              checked={status.captureWorkers}
              onChange={(v) => void simpleAction('debug-workers', async () => {
                await envkit.debug.setCaptureWorkers(name, v);
                await refreshStatus();
              })}
            />
            <Badge tone="primary">
              {t(`siteDetail.debug.framework.${status.collector.framework ?? 'laravel'}`)}
            </Badge>
          </div>
        )}
      </Section>

      {/* Sub-tabs: one signal kind at a time, each with its live count. */}
      <Tabs
        idPrefix="debug"
        aria-label={t('siteDetail.debug.title')}
        active={activeType}
        onSelect={setActiveType}
        tabs={TYPES.map((type) => {
          const n = counts.get(type) ?? 0;
          const active = activeType === type;
          return {
            id: type,
            label: (
              <>
                {t(`siteDetail.debug.type.${type}`)}
                {n > 0 && (
                  <Badge tone={active ? 'neutral' : 'muted'} count className="ms-1.5">
                    {n}
                  </Badge>
                )}
              </>
            ),
          };
        })}
      />

      {/* Toolbar: branch · search · stream controls */}
      <div className="flex items-center gap-2">
        {branches.length > 0 && (
          <Dropdown
            controlSize="sm"
            value={branch}
            ariaLabel={t('siteDetail.debug.branch')}
            className="w-44 shrink-0"
            options={[
              { value: '', label: t('siteDetail.debug.allBranches') },
              ...branches.map((b) => ({ value: b, label: b })),
            ]}
            onChange={(v) => setBranch(v)}
          />
        )}
        <SearchInput
          wrapperClassName="flex-1"
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          placeholder={t('siteDetail.debug.searchPlaceholder')}
          aria-label={t('siteDetail.debug.searchPlaceholder')}
        />
        {paused && (
          <span className="shrink-0">
            <StatusPill state="paused">{t('siteDetail.debug.paused')}</StatusPill>
          </span>
        )}
        <div className="flex shrink-0 items-center gap-2">
          <Button
            variant={paused ? 'primary' : 'ghost'}
            size="sm"
            onClick={togglePause}
            title={t(`siteDetail.debug.${pauseControl(paused).action}`)}
          >
            <Icon name={pauseControl(paused).icon} size={14} />
            <span>{t(`siteDetail.debug.${pauseControl(paused).action}`)}</span>
          </Button>
          <Button variant="ghost" size="sm" onClick={() => void clear()}>
            <Icon name="clear" />
            <span>{t('siteDetail.debug.clear')}</span>
          </Button>
        </div>
      </div>

      {/* Stream — grouped by request */}
      <div className="relative" {...tabPanelProps('debug', activeType)}>
        <div
          ref={listRef}
          onScroll={onScroll}
          className="flex max-h-[60vh] min-h-[8rem] flex-col divide-y divide-border/50 overflow-auto rounded-lg border border-border/60"
        >
          {visible.length === 0 ? (
            <Empty className="rounded-none border-0">
              {!status.enabled
                ? t('siteDetail.debug.emptyDisabled')
                : search.trim()
                  ? t('siteDetail.debug.emptySearch')
                  : t('siteDetail.debug.empty')}
            </Empty>
          ) : (
            groups.map((g) => (
              <div key={g.key} className="flex flex-col">
                <div className="flex items-center justify-between gap-2 px-3 pt-3 pb-1.5">
                  <span className="truncate font-mono text-xs font-medium text-foreground">
                    {g.request ?? (g.worker ? t('siteDetail.debug.worker') : t('siteDetail.debug.noRequest'))}
                  </span>
                  <span className="shrink-0 tabular-nums text-xs text-text-muted">
                    {t('siteDetail.debug.groupCount', {
                      count: g.events.length,
                      type: t(`siteDetail.debug.type.${activeType}`),
                    })}
                  </span>
                </div>
                {g.events.map((event) => (
                  <DebugRow key={event.id} event={event} t={t} />
                ))}
              </div>
            ))
          )}
        </div>
        {!autoScroll && visible.length > 0 && (
          <button
            type="button"
            onClick={() => {
              setAutoScroll(true);
              const el = listRef.current;
              if (el) el.scrollTop = 0;
            }}
            className="absolute top-3 left-1/2 -translate-x-1/2 rounded-full border border-border bg-popover px-3 py-1 text-xs font-medium text-foreground shadow-md transition-colors hover:bg-surface"
          >
            {t('siteDetail.debug.jumpToLatest')}
          </button>
        )}
      </div>
    </div>
  );
}

function DebugRow({
  event,
  t,
}: {
  event: DebugEvent;
  t: ReturnType<typeof useTranslation>['t'];
}) {
  const [expanded, setExpanded] = useState(false);
  const failed = event.type === 'job' && event.data?.['state'] === 'failed';
  const bindings = Array.isArray(event.data?.['bindings'])
    ? (event.data?.['bindings'] as unknown[])
    : null;
  const connection = typeof event.data?.['connection'] === 'string'
    ? (event.data?.['connection'] as string)
    : '';
  const expandable = event.type === 'query' && ((bindings && bindings.length > 0) || !!connection);
  const cacheOp = event.type === 'cache' && typeof event.data?.['op'] === 'string'
    ? (event.data?.['op'] as string)
    : '';
  const cacheStore = event.type === 'cache' && typeof event.data?.['store'] === 'string'
    ? (event.data?.['store'] as string)
    : '';

  const copyValue = () => (event.type === 'dump' && event.html ? htmlToText(event.html) : event.label);

  return (
    <div className="group border-t border-border/30 px-3 py-2.5 transition-colors hover:bg-surface/40 animate-in fade-in-0 slide-in-from-bottom-1 duration-200">
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-mono text-2xs tabular-nums text-text-muted/80">
          {fmtTime(event.ts)}
        </span>
        <span className="w-12 shrink-0 font-mono text-2xs font-semibold uppercase text-text-muted">
          {t(`siteDetail.debug.type.${event.type}`)}
        </span>
        {event.flags?.includes('n+1') && <Badge tone="warning">N+1</Badge>}
        {event.flags?.includes('slow') && <Badge tone="warning">{t('siteDetail.debug.slow')}</Badge>}
        {failed && <Badge tone="danger">{String(event.data?.['state'])}</Badge>}
        {cacheOp && (
          <Badge tone={cacheOp === 'miss' ? 'warning' : cacheOp === 'forget' ? 'neutral' : 'primary'}>
            {t(`siteDetail.debug.cacheOp.${cacheOp}`)}
          </Badge>
        )}
        {cacheStore && (
          <span className="font-mono text-xs text-text-muted">{cacheStore}</span>
        )}
        {typeof event.durationMs === 'number' && (
          <span className="font-mono text-xs tabular-nums text-text-muted">{event.durationMs} ms</span>
        )}
        {event.worker && <Badge tone="neutral">{t('siteDetail.debug.worker')}</Badge>}
        <span className="ms-auto flex items-center gap-2">
          {event.source?.file && (
            <span className="truncate font-mono text-xs text-text-muted">
              {event.source.file.split(/[\\/]/).pop()}:{event.source.line}
            </span>
          )}
          <CopyButton
            value={copyValue}
            label={t('siteDetail.debug.copy')}
            iconSize={13}
            className="size-6 border-transparent bg-transparent text-text-muted opacity-0 transition-opacity hover:text-foreground focus-visible:opacity-100 group-hover:opacity-100"
          />
        </span>
      </div>

      {event.type === 'dump' && event.html ? (
        <div
          className="mt-2 max-h-80 overflow-auto rounded-md bg-background/60 p-2.5 text-xs"
          dangerouslySetInnerHTML={{ __html: sanitizeDumpHtml(event.html) }}
        />
      ) : (
        <pre className="mt-1.5 whitespace-pre-wrap break-all font-mono text-xs leading-relaxed text-text-secondary">
          {event.label}
        </pre>
      )}

      {expandable && (
        <div className="mt-1.5">
          <button
            type="button"
            onClick={() => setExpanded((v) => !v)}
            className="inline-flex items-center gap-1 text-2xs font-medium text-text-muted hover:text-foreground"
          >
            <Icon name={expanded ? 'chevronDown' : 'chevronRight'} size={12} />
            {t('siteDetail.debug.details')}
          </button>
          {expanded && (
            <div className="mt-1.5 space-y-1 rounded-md border border-border bg-background/50 p-2.5 font-mono text-2xs text-text-secondary">
              {connection && (
                <div>
                  <span className="text-text-muted">{t('siteDetail.debug.connection')}: </span>
                  {connection}
                </div>
              )}
              {bindings && bindings.length > 0 && (
                <div className="break-all">
                  <span className="text-text-muted">{t('siteDetail.debug.bindings')}: </span>
                  [{bindings.map((b) => JSON.stringify(b)).join(', ')}]
                </div>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
