import { useCallback, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Button, Empty, Hint, NewDot, SearchInput, Section, SegmentedControl, Spinner } from '@/components/ui/primitives';
import { ltr } from '@/lib/bidi';
import { memoryShare, useProcessMonitor } from '@/lib/process-monitor';
import { SEARCH_MIN_GROUPS, heaviestId, holdOrder, viewGroups, type MonitorFilter, type MonitorSort } from '@/lib/process-monitor-view';
import { useSeenFeature } from '@/lib/seen-feature';
import { formatBytes, formatCpu } from '@/lib/site-usage';
import { useStore } from '@/lib/store';
import { cn } from '@/lib/utils';
import type { ProcessMonitorReport } from '@shared/process-monitor-types';
import { FreeMemoryDialog } from './monitor/FreeMemoryDialog';
import { GroupRow, ROW_GRID, type RowSite } from './monitor/GroupRow';
import { useMonitorNames } from './monitor/names';
import { useMonitorActions } from './monitor/use-monitor-actions';

function Summary({ report }: { report: ProcessMonitorReport }) {
  const { t } = useTranslation();
  const { computer } = report;
  const items = [
    { label: t('monitor.total.memory'), value: formatBytes(report.rssBytes) },
    { label: t('monitor.total.cpu'), value: report.cpuReady ? formatCpu(report.cpuPercent) : '—' },
    { label: t('monitor.total.processes'), value: String(report.processCount) },
    // The whole computer beside EnvKit's part, when the engine could read it.
    ...(computer ? [{ label: t('monitor.computer'), value: formatBytes(computer.availableBytes), note: t('monitor.availableOf', { size: ltr(formatBytes(computer.totalBytes)) }) }] : []),
  ];
  return (
    <dl className="flex flex-wrap gap-x-8 gap-y-2">
      {items.map((it) => (
        <div key={it.label} className="flex items-baseline gap-2">
          <dt className="text-sm text-text-secondary">{it.label}</dt>
          <dd className="text-base font-semibold tabular-nums text-foreground">
            <bdi>{it.value}</bdi>
            {'note' in it && <span className="ms-1.5 text-sm font-normal text-text-muted">{it.note}</span>}
          </dd>
        </div>
      ))}
    </dl>
  );
}

/** A column's name that sorts by it. */
function SortButton({ by, sort, onSort, end, children }: { by: MonitorSort; sort: MonitorSort; onSort: (s: MonitorSort) => void; end?: boolean; children: string }) {
  const { t } = useTranslation();
  const active = sort === by;
  return (
    <button
      type="button"
      aria-pressed={active}
      aria-label={t(`monitor.sort.${by}`)}
      title={t(`monitor.sort.${by}`)}
      onClick={() => onSort(by)}
      className={cn(
        '-my-1 inline-flex min-h-6 items-center gap-1 rounded text-xs font-medium transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
        end ? 'justify-self-end' : 'justify-self-start',
        active ? 'text-foreground' : 'text-text-muted',
      )}
    >
      {children}
      {active && <Icon name="chevronDown" size={12} className={by === 'name' ? 'rotate-180' : undefined} />}
    </button>
  );
}

/** The store's sites as the rows need them; each keeps its object until something in it changes. */
function useRowSites(): ReadonlyMap<string, RowSite> {
  const { status } = useStore();
  const kept = useRef(new Map<string, { text: string; site: RowSite }>());
  return useMemo(() => {
    const next = new Map<string, { text: string; site: RowSite }>();
    for (const { name, root, framework, stack, nodeStack, asleep, enabled, custom_config } of status?.sites ?? []) {
      const site: RowSite = { name, root, framework, stack, nodeStack, asleep, enabled, custom_config };
      const text = JSON.stringify(site);
      const before = kept.current.get(name);
      next.set(name, before?.text === text ? before : { text, site });
    }
    kept.current = next;
    return new Map([...next].map(([name, e]) => [name, e.site]));
  }, [status?.sites]);
}

/** Every process EnvKit started, with memory and CPU ("EnvKit (38) 9.5 GB" in Task Manager). */
export function Monitor() {
  const { t } = useTranslation();
  const { report, refresh, accept, error, refreshing } = useProcessMonitor();
  const names = useMonitorNames();
  const sites = useRowSites();
  const { actions, dialog } = useMonitorActions(refresh);
  const freeFeature = useSeenFeature('feat-monitor-free-memory');
  const [freeing, setFreeing] = useState<ProcessMonitorReport | null>(null);
  const [sort, setSort] = useState<MonitorSort>('memory');
  const [filter, setFilter] = useState<MonitorFilter>('all');
  const [query, setQuery] = useState('');
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());
  const toggle = useCallback((id: string) => {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);

  // While the user is on the list (the pointer over it, a control in it focused, a row's menu
  // open) the rows keep their places: a tick must not move a button away or drop the focus.
  const listRef = useRef<HTMLUListElement>(null);
  const pointerOn = useRef(false);
  const isHeld = useCallback(() => {
    const list = listRef.current;
    return pointerOn.current || (list !== null && (list.contains(document.activeElement) || list.querySelector('[aria-haspopup="menu"][aria-expanded="true"]') !== null));
  }, []);
  const shown = useRef<{ view: string; ids: string[] }>({ view: '', ids: [] });
  const groups = useMemo(() => {
    if (!report) return [];
    const next = viewGroups(report.groups, { sort, filter, query, labelOf: names.group });
    const view = `${sort} ${filter} ${query}`;
    const ids = next.map((g) => g.id);
    const order = shown.current.view === view && isHeld() ? holdOrder(shown.current.ids, ids) : ids;
    shown.current = { view, ids: order };
    const byId = new Map(next.map((g) => [g.id, g]));
    return order.map((id) => byId.get(id)!);
  }, [report, sort, filter, query, names, isHeld]);

  const heaviest = report ? heaviestId(report.groups) : null;
  const most = report?.groups.reduce((n, g) => Math.max(n, g.rssBytes), 0) ?? 0;
  // Kept once it was used: a list that got short must not take the typed text away.
  const searchable = (report?.groups.length ?? 0) >= SEARCH_MIN_GROUPS || query !== '';

  const metricHint =
    report?.memoryMetric === 'workingSet'
      ? t('monitor.metric.workingSet')
      : report?.memoryMetric === 'footprint'
        ? t('monitor.metric.footprint')
        : null;

  return (
    <div className="flex flex-col gap-5">
      {/* The page title (TopBar) already names the page: no second title on the card. */}
      <Section>
        <div className="mb-4 flex flex-wrap items-start justify-between gap-x-6 gap-y-3">
          <Hint className="min-w-0 max-w-[70ch] flex-1 basis-80">
            {t(window.envkit?.platform === 'win32' ? 'monitor.intro' : window.envkit?.platform === 'linux' ? 'monitor.introLinux' : 'monitor.introOther')}
          </Hint>
          <div className="flex shrink-0 items-center gap-2">
            <Button variant="ghost" size="sm" onClick={refresh} busy={refreshing}>
              <Icon name="refresh" size={14} />
              {t('monitor.refresh')}
            </Button>
            <Button
              variant="outline"
              size="sm"
              disabled={!report?.measured}
              onClick={() => {
                freeFeature.markSeen();
                setFreeing(report);
              }}
            >
              <Icon name="memory" size={14} />
              {t('monitor.free.button')}
              {!freeFeature.seen && <NewDot className="ms-1.5" title={t('nav.newFeature')} />}
            </Button>
          </div>
        </div>
        {!report && error ? (
          <Empty
            tone="danger"
            action={
              <Button size="sm" variant="outline" onClick={refresh} busy={refreshing}>
                {t('common.retry')}
              </Button>
            }
          >
            {t('monitor.loadFailed', { reason: error })}
          </Empty>
        ) : !report ? (
          <div className="flex items-center gap-2 py-6 text-sm text-text-secondary" role="status">
            <Spinner />
            {t('monitor.loading')}
          </div>
        ) : !report.measured ? (
          <Empty>{t('monitor.unavailable')}</Empty>
        ) : report.groups.length === 0 ? (
          <Empty>{t('monitor.empty')}</Empty>
        ) : (
          <>
            <Summary report={report} />
            {!report.cpuReady && <Hint className="mt-2 text-xs">{t('monitor.cpuPending')}</Hint>}
            <div className="mt-5 flex flex-wrap items-center gap-3">
              <SegmentedControl<MonitorFilter>
                aria-label={t('monitor.filter.label')}
                value={filter}
                onChange={setFilter}
                options={[
                  { value: 'all', label: t('monitor.filter.all') },
                  { value: 'site', label: t('monitor.filter.site') },
                  { value: 'service', label: t('monitor.filter.service') },
                ]}
              />
              {searchable && (
                <SearchInput
                  wrapperClassName="ms-auto w-72 max-w-full"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={t('monitor.search')}
                  aria-label={t('monitor.search')}
                />
              )}
            </div>
            <div className="mt-3 flex items-center gap-x-2 border-b border-border px-2 pb-2">
              <div className={cn(ROW_GRID, 'min-w-0 flex-1')}>
                <span className="w-12" />
                <SortButton by="name" sort={sort} onSort={setSort}>{t('monitor.col.name')}</SortButton>
                <SortButton by="memory" sort={sort} onSort={setSort} end>{t('monitor.col.memory')}</SortButton>
                <SortButton by="cpu" sort={sort} onSort={setSort} end>{t('monitor.col.cpu')}</SortButton>
              </div>
              <span className="w-8 shrink-0" />
            </div>
            {groups.length === 0 ? (
              <Empty className="mt-3">{t('monitor.noMatch')}</Empty>
            ) : (
              <ul
                ref={listRef}
                className="mt-1 flex flex-col"
                onPointerEnter={() => (pointerOn.current = true)}
                onPointerLeave={() => (pointerOn.current = false)}
              >
                {groups.map((g) => (
                  <GroupRow
                    key={g.id}
                    group={g}
                    site={g.kind === 'site' ? sites.get(g.label) : undefined}
                    share={Math.round(memoryShare(g, most) * 100) / 100}
                    heaviest={g.id === heaviest}
                    cpuReady={report.cpuReady}
                    expanded={expanded.has(g.id)}
                    onToggle={toggle}
                    names={names}
                    actions={actions}
                    isHeld={isHeld}
                  />
                ))}
              </ul>
            )}
            <div className="mt-4 flex flex-col gap-1">
              {metricHint && <Hint className="text-xs">{metricHint}</Hint>}
              <Hint className="text-xs">{t('monitor.notListed')}</Hint>
            </div>
          </>
        )}
      </Section>
      {dialog}
      {freeing && <FreeMemoryDialog report={freeing} onClose={() => setFreeing(null)} onMeasured={accept} />}
    </div>
  );
}
