import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate } from 'react-router-dom';
import { Badge, Button, Empty, IconButton, Panel, PANEL_CLASS, SearchInput, Spinner, StatusDot, StatusPill, Toggle } from '@/components/ui/primitives';
import { CopyButton } from '@/components/ui/CopyButton';
import { FrameworkLogo } from '@/components/FrameworkLogo';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { useConfirm } from '@/lib/use-confirm';
import { prettifyError } from '@/lib/pretty-error';
import { LoadFailed } from '@/components/ui/LoadFailed';
import { envkit } from '@/lib/envkit';
import { fmtTime, htmlToText, sanitizeDumpHtml } from '@/lib/dump-html';
import { siteLogoId } from '@/lib/framework';
import { useStore } from '@/lib/store';
import { newestFirst, pauseControl } from '@/lib/stream-view';
import { useSlidingIndicator } from '@/lib/use-sliding-indicator';
import { cn } from '@/lib/utils';
import type { DebugEvent, DumpsStatus } from '@shared/ipc';

const MAX_ROWS = 500;
const SNIPPET = "dump($user);\n\ndd($request->all());";

/** Plain text of a dump, for search and copy. */
function dumpText(event: DebugEvent): string {
  const text = typeof event.data?.['text'] === 'string' ? (event.data['text'] as string) : '';
  return text || (event.html ? htmlToText(event.html) : event.label);
}

/** "GET /orders/42" → method + path, so the method can wear its own chip. */
function splitRequest(request?: string): { method: string; path: string } | null {
  if (!request) return null;
  const m = /^([A-Z]+)\s+(.*)$/.exec(request);
  return m ? { method: m[1], path: m[2] } : { method: '', path: request };
}

interface RequestGroup {
  key: string;
  site: string;
  request?: string;
  worker?: boolean;
  ts: number;
  events: DebugEvent[];
}

/** Consecutive dumps from one request (newest first) share a header. */
function groupByRequest(events: DebugEvent[]): RequestGroup[] {
  const groups: RequestGroup[] = [];
  for (const ev of events) {
    const last = groups[groups.length - 1];
    if (last && ev.requestId && last.key === `${ev.site}:${ev.requestId}`) {
      last.events.push(ev);
      continue;
    }
    groups.push({
      key: ev.requestId ? `${ev.site}:${ev.requestId}` : `ev:${ev.id}`,
      site: ev.site,
      request: ev.request,
      worker: ev.worker,
      ts: ev.ts,
      events: [ev],
    });
  }
  return groups;
}

/**
 * Dumps page: dump()/dd() from every PHP site in one place, newest first,
 * grouped by the request that produced them. Capture runs through a php.ini
 * auto_prepend_file (no project code); rows stream in over the same hub events
 * the Debug tab uses, only while the window is visible.
 */
export function Dumps() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const { runAction } = useAction();
  const { status: stack, config } = useStore();

  const [status, setStatus] = useState<DumpsStatus | null>(null);
  const [events, setEvents] = useState<DebugEvent[]>([]);
  const [site, setSite] = useState('');
  const [query, setQuery] = useState('');
  const [paused, setPaused] = useState(false);
  const [busy, setBusy] = useState(false);
  const pausedRef = useRef(false);
  pausedRef.current = paused;
  const listRef = useRef<HTMLDivElement>(null);

  const [loadError, setLoadError] = useState<string | null>(null);
  const { confirm, dialog: confirmDialog } = useConfirm();
  const refreshStatus = useCallback(async () => {
    try {
      setStatus(await envkit.dumps.status());
      setLoadError(null);
    } catch (err) {
      /* keep last good; with none yet, the page says why (below) */
      setLoadError(prettifyError(err));
    }
  }, []);

  // Always the whole tail: the site list counts every site, and filtering is
  // a view over it (no reload, no lost rows when switching back to All).
  const reloadEvents = useCallback(async () => {
    try {
      setEvents(await envkit.dumps.tail({ limit: MAX_ROWS }));
    } catch {
      /* ignore */
    }
  }, []);

  // Also when the store read the config again: an assistant or the CLI may have switched capture.
  useEffect(() => void refreshStatus(), [refreshStatus, config]);
  useEffect(() => void reloadEvents(), [reloadEvents]);

  // Live stream: subscribed only while visible; a return to the window reloads
  // the tail so nothing captured in the meantime is missed. No polling.
  useEffect(() => {
    let unsub: (() => void) | null = null;
    const start = () => {
      if (unsub) return;
      unsub = envkit.debug.onEvent((event) => {
        if (event.type !== 'dump' || pausedRef.current) return;
        setEvents((prev) => {
          if (prev.some((e) => e.id === event.id)) return prev;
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
  }, [reloadEvents]);

  const counts = useMemo(() => {
    const m = new Map<string, number>();
    for (const e of events) m.set(e.site, (m.get(e.site) ?? 0) + 1);
    return m;
  }, [events]);

  const q = query.trim().toLowerCase();
  const groups = useMemo(() => {
    const shown = newestFirst(events).filter((e) => (!site || e.site === site) && (!q || `${dumpText(e)} ${e.label} ${e.source?.file ?? ''} ${e.request ?? ''}`.toLowerCase().includes(q)));
    return groupByRequest(shown);
  }, [events, site, q]);
  const shownCount = groups.reduce((n, g) => n + g.events.length, 0);

  const pill = useSlidingIndicator(listRef, '[aria-current="true"]', [site, status?.sites.length]);

  const toggle = (key: string, run: () => Promise<unknown>) =>
    runAction({
      key,
      successToast: false,
      run: async () => {
        setBusy(true);
        try {
          await run();
          await refreshStatus();
        } finally {
          setBusy(false);
        }
      },
    });

  const togglePause = () => {
    setPaused((p) => {
      const next = !p;
      if (!next) void reloadEvents();
      return next;
    });
  };

  // Clear removes every dump of the site (or of all sites), whatever the search shows: it
  // cannot be undone, so it asks first and names that scope.
  const clear = async () => {
    const ok = await confirm({
      title: t('ux3.dumpsClearTitle'),
      message: site ? t('ux3.dumpsClearSite', { site }) : t('ux3.dumpsClearAll'),
      confirmLabel: t('dumps.clear'),
      variant: 'danger',
    });
    if (!ok) return;
    void runAction({
      key: 'dumps-clear',
      successToast: false,
      run: async () => {
        await envkit.dumps.clear(site || undefined);
        setEvents((prev) => (site ? prev.filter((e) => e.site !== site) : []));
      },
    });
  };
  // What Clear would remove (not what the search shows).
  const clearable = site ? events.some((e) => e.site === site) : events.length > 0;

  if (!status && loadError) {
    return <LoadFailed error={loadError} onRetry={() => void refreshStatus()} />;
  }
  if (!status) {
    return (
      <div className="flex items-center gap-2 text-sm text-text-secondary">
        <Spinner /> {t('siteDetail.loading')}
      </div>
    );
  }

  const selected = site ? status.sites.find((s) => s.name === site) ?? null : null;
  const capturing = selected ? selected.enabled : status.global || status.sites.some((s) => s.enabled);
  const siteInfo = (name: string) => stack?.sites?.find((s) => s.name === name);
  const logoFor = (name: string) => {
    const info = siteInfo(name);
    return info ? siteLogoId(info) : 'php';
  };

  const siteButton = (name: string, label: string, count: number, on: boolean, logo?: string) => {
    const isActive = site === name;
    return (
      <button
        key={name || '__all'}
        type="button"
        aria-current={isActive ? 'true' : undefined}
        onClick={() => setSite(name)}
        className={cn(
          'relative flex h-9 w-full min-w-0 cursor-pointer items-center gap-2.5 rounded-lg px-2.5 text-start text-sm transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60',
          isActive ? 'font-medium text-foreground' : 'text-text-secondary hover:bg-surface/60 hover:text-foreground',
        )}
      >
        {logo ? <FrameworkLogo id={logo} size={16} title={label} /> : <Icon name="layers" size={16} className="shrink-0 text-text-muted" aria-hidden />}
        <span className="min-w-0 flex-1 truncate">{label}</span>
        {count > 0 && <Badge tone="muted" count>{count}</Badge>}
        <StatusDot state={on ? 'running' : 'stopped'} size="xs" title={on ? t('dumps.capturing') : t('dumps.off')} />
      </button>
    );
  };

  // Capture can be on for single sites with the switch for every site off.
  const someOn = status.sites.some((s) => s.enabled);

  return (
    <div className="grid h-full grid-cols-1 gap-5 md:grid-cols-[15rem_minmax(0,1fr)]">
      {/* Capture + sites */}
      <aside className="-mx-1 flex min-h-0 flex-col gap-4 overflow-y-auto px-1 pt-1">
        <div className={cn(PANEL_CLASS, 'flex flex-col gap-3 p-3.5')}>
          <div className="flex items-center gap-2">
            <StatusDot state={status.global || someOn ? 'running' : 'stopped'} />
            <span className="text-sm font-semibold text-foreground">
              {t(status.global ? 'dumps.capturingAll' : someOn ? 'dumps.capturingSome' : 'dumps.captureOffAll')}
            </span>
          </div>
          <Toggle
            label={t('dumps.globalToggle')}
            checked={status.global}
            disabled={busy}
            onChange={(v) => void toggle('dumps-global', () => envkit.dumps.setGlobal(v))}
          />
          <p className="text-2xs leading-relaxed text-text-muted">{t('dumps.globalHint')}</p>
        </div>

        {status.sites.length === 0 ? (
          <div className="flex flex-col items-start gap-2 px-2.5">
            <p className="text-sm text-text-muted">{t('dumps.noPhpSites')}</p>
            <Button variant="outline" size="sm" onClick={() => navigate('/sites')}>
              <Icon name="plus" size={13} aria-hidden />
              {t('ux.dumps.addSite')}
            </Button>
          </div>
        ) : (
          <div ref={listRef} className="relative isolate flex flex-col gap-0.5">
            {pill && <span aria-hidden style={pill} className="rounded-lg bg-surface shadow-sm" />}
            {siteButton('', t('dumps.allSites'), events.length, status.global || someOn)}
            <span className="px-2.5 pt-3 pb-1 text-xs font-medium text-text-muted">{t('dumps.sites')}</span>
            {status.sites.map((s) => siteButton(s.name, siteInfo(s.name)?.hostname ?? s.name, counts.get(s.name) ?? 0, s.enabled, logoFor(s.name)))}
          </div>
        )}
      </aside>

      {/* Stream */}
      <Panel flush className="flex min-h-0 flex-col">
        <header className="flex min-w-0 flex-wrap items-center gap-3 border-b border-border/60 px-4 py-3">
          <div className="flex min-w-40 flex-1 items-center gap-3">
            <span className="flex size-9 shrink-0 items-center justify-center rounded-[10px] bg-surface-raised/60 ring-1 ring-inset ring-border">
              {selected ? <FrameworkLogo id={logoFor(selected.name)} size={18} /> : <Icon name="code" size={17} className="text-text-secondary" aria-hidden />}
            </span>
            <div className="flex min-w-0 flex-col">
              <h2 className="truncate text-sm font-semibold text-foreground">
                {selected ? siteInfo(selected.name)?.hostname ?? selected.name : t('dumps.allSites')}
              </h2>
              <span className="text-xs text-text-muted">{t('dumps.count', { count: shownCount })}</span>
            </div>
            {capturing && (
              <StatusPill state={paused ? 'paused' : 'running'} pulse={!paused}>
                {paused ? t('dumps.paused') : t('dumps.live')}
              </StatusPill>
            )}
          </div>
          <div className="flex min-w-0 shrink items-center gap-2">
            <SearchInput
              wrapperClassName="w-52 min-w-32 shrink"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t('dumps.search')}
              aria-label={t('dumps.search')}
            />
            <IconButton size="sm" onClick={togglePause} label={t(`dumps.${pauseControl(paused).action}`)}>
              <Icon name={pauseControl(paused).icon} size={14} />
            </IconButton>
            <IconButton size="sm" tone="danger" onClick={() => void clear()} disabled={!clearable} label={t('dumps.clear')}>
              <Icon name="clear" size={14} />
            </IconButton>
          </div>
        </header>
        {selected && (
          <div className="flex flex-wrap items-center gap-x-4 gap-y-1 border-b border-border/60 bg-background/30 px-4 py-2">
            <Toggle
              label={t('dumps.siteToggle')}
              checked={selected.enabled}
              disabled={busy || status.global || (selected.unavailable !== undefined && !selected.enabled)}
              onChange={(v) => void toggle(`dumps-site-${selected.name}`, () => envkit.dumps.setSite(selected.name, v))}
            />
            {status.global && <span className="text-xs text-text-muted">{t('dumps.globalOnNote')}</span>}
            {selected.unavailable === 'custom_config' && <span className="text-xs text-warning">{t('dumps.customConfigNote')}</span>}
          </div>
        )}

        <div className="min-h-0 flex-1 overflow-y-auto bg-background p-4">
          {groups.length === 0 ? (
            <EmptyStream
              capturing={capturing}
              filtered={Boolean(q) && events.length > 0}
              onEnable={() => void toggle('dumps-global', () => envkit.dumps.setGlobal(true))}
              busy={busy}
            />
          ) : (
            <ol className="flex flex-col gap-5">
              {groups.map((g) => (
                <RequestBlock key={g.key} group={g} logo={logoFor(g.site)} host={siteInfo(g.site)?.hostname ?? g.site} showSite={!site} />
              ))}
            </ol>
          )}
        </div>
      </Panel>
      {confirmDialog}
    </div>
  );
}

function EmptyStream({ capturing, filtered, onEnable, busy }: { capturing: boolean; filtered: boolean; onEnable: () => void; busy: boolean }) {
  const { t } = useTranslation();
  if (filtered) {
    return <Empty className="border-0 py-16">{t('dumps.noMatch')}</Empty>;
  }
  return (
    <div className="mx-auto flex max-w-md flex-col items-center gap-4 py-14 text-center">
      <span className="flex size-12 items-center justify-center rounded-xl bg-surface-raised/60 ring-1 ring-inset ring-border">
        <Icon name={capturing ? 'code' : 'pause'} size={20} className={capturing ? 'text-primary' : 'text-text-muted'} aria-hidden />
      </span>
      <div className="flex flex-col gap-1.5">
        <h3 className="text-base font-semibold text-foreground">{capturing ? t('dumps.waitingTitle') : t('dumps.offTitle')}</h3>
        <p className="text-sm text-text-secondary">{capturing ? t('dumps.waiting') : t('dumps.intro')}</p>
      </div>
      <pre dir="ltr" className="w-full rounded-lg bg-surface/60 px-4 py-3 text-start font-mono text-xs text-text-secondary ring-1 ring-inset ring-border">
        <span className="text-accent">dump</span>($user);{'\n\n'}
        <span className="text-accent">dd</span>($request-&gt;all());
      </pre>
      <CopyButton value={SNIPPET} iconSize={13} className="-mt-2">
        {t('dumps.copySnippet')}
      </CopyButton>
      {!capturing && (
        <Button variant="primary" size="sm" busy={busy} onClick={onEnable}>
          <Icon name="play" size={14} />
          {t('dumps.turnOn')}
        </Button>
      )}
    </div>
  );
}

const METHOD_TONE: Record<string, string> = {
  GET: 'text-accent ring-accent/30 bg-accent/10',
  POST: 'text-success ring-success/30 bg-success/10',
  PUT: 'text-warning ring-warning/30 bg-warning/10',
  PATCH: 'text-warning ring-warning/30 bg-warning/10',
  DELETE: 'text-danger ring-danger/30 bg-danger/10',
};

/** One request's dumps under a header: method · path · site · time. */
const RequestBlock = memo(function RequestBlock({
  group,
  logo,
  host,
  showSite,
}: {
  group: RequestGroup;
  logo: string;
  host: string;
  showSite: boolean;
}) {
  const { t } = useTranslation();
  const req = splitRequest(group.request);
  return (
    <li className="flex flex-col">
      <div className="flex min-w-0 items-center gap-2.5 rounded-lg bg-surface/70 px-3 py-2 ring-1 ring-inset ring-border">
        {req ? (
          <>
            {req.method && (
              <span className={cn('shrink-0 rounded-md px-1.5 py-0.5 font-mono text-2xs font-semibold ring-1 ring-inset', METHOD_TONE[req.method] ?? 'text-text-secondary ring-border')}>
                {req.method}
              </span>
            )}
            <span dir="ltr" className="min-w-0 truncate font-mono text-xs text-foreground" title={group.request}>
              {req.path}
            </span>
          </>
        ) : (
          <span className="text-xs text-text-secondary">{group.worker ? t('dumps.worker') : t('dumps.cli')}</span>
        )}
        <span className="ms-auto flex shrink-0 items-center gap-2 text-xs text-text-muted">
          {showSite && (
            <span className="flex items-center gap-1.5">
              <FrameworkLogo id={logo} size={13} />
              <span dir="ltr">{host}</span>
            </span>
          )}
          <span dir="ltr" className="font-mono tabular-nums">{fmtTime(group.ts)}</span>
        </span>
      </div>
      <div className="ms-3 flex flex-col border-s border-border/70 ps-3">
        {group.events.map((ev) => (
          <DumpRow key={ev.id} event={ev} />
        ))}
      </div>
    </li>
  );
});

const DumpRow = memo(function DumpRow({ event }: { event: DebugEvent }) {
  const { t } = useTranslation();
  const file = event.source?.file ?? '';
  return (
    <div className="group flex flex-col gap-1.5 py-2.5">
      <div className="flex min-w-0 items-center gap-2">
        {event.label && event.label !== 'dump' && (
          <span className="rounded-md bg-surface-raised/60 px-1.5 py-0.5 font-mono text-2xs text-text-secondary">{event.label}</span>
        )}
        {file && (
          <span dir="ltr" className="min-w-0 truncate font-mono text-xs text-text-muted" title={`${file}:${event.source?.line ?? 0}`}>
            {file.split(/[\\/]/).pop()}
            <span className="text-text-muted/70">:{event.source?.line ?? 0}</span>
          </span>
        )}
        <CopyButton
          value={() => dumpText(event)}
          label={t('dumps.copy')}
          iconSize={13}
          className="ms-auto size-7 opacity-0 transition-opacity focus-visible:opacity-100 group-hover:opacity-100"
        />
      </div>
      {event.html ? (
        <div
          dir="ltr"
          className="max-h-96 overflow-auto rounded-lg text-xs [&_pre.sf-dump]:rounded-lg [&_pre.sf-dump]:px-3.5 [&_pre.sf-dump]:py-3"
          dangerouslySetInnerHTML={{ __html: sanitizeDumpHtml(event.html) }}
        />
      ) : (
        <pre dir="ltr" className="whitespace-pre-wrap break-all rounded-lg bg-background/70 p-3 font-mono text-xs text-text-secondary ring-1 ring-inset ring-border">
          {dumpText(event)}
        </pre>
      )}
    </div>
  );
});
