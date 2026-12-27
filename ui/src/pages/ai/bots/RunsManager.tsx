import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { BotId, RunRecord } from '@shared/ai-ops';
import { Icon } from '@/components/Icon';
import { Dropdown } from '@/components/ui/Dropdown';
import { Button, Empty, NewDot, SegmentedControl } from '@/components/ui/primitives';
import {
  DEFAULT_RUN_FILTER,
  deleteBlocker,
  filterRuns,
  groupRunsByDay,
  isFilterActive,
  runFacets,
  type RunDayGroup,
  type RunFilter,
  type RunRange,
} from '@/lib/ai-runs-filter';
import { botDef } from './bots';
import { RunsList } from './RunsList';
import { useRunDelete } from './useRunDelete';

const RANGES: RunRange[] = ['today', 'week', 'month', 'all'];

/** The Runs tab: every run, filtered by site / bot / date, grouped by day, deletable. */
export function RunsManager({ runs, onOpen }: { runs: RunRecord[]; onOpen: (id: string) => void }) {
  const { t, i18n } = useTranslation();
  const [filter, setFilter] = useState<RunFilter>(DEFAULT_RUN_FILTER);
  const del = useRunDelete();

  const facets = useMemo(() => runFacets(runs), [runs]);
  // A filter on a site / bot whose runs were all deleted falls back to "all".
  const effective: RunFilter = {
    ...filter,
    site: facets.sites.some((s) => s.name === filter.site) ? filter.site : '',
    bot: filter.bot && facets.bots.includes(filter.bot) ? filter.bot : '',
  };
  const now = Date.now();
  const shown = filterRuns(runs, effective, now);
  const groups = groupRunsByDay(shown, now);
  const clearable = shown.filter((r) => !deleteBlocker(r));

  const set = (patch: Partial<RunFilter>) => {
    del.markSeen();
    setFilter((f) => ({ ...f, ...patch }));
  };

  const dateFmt = new Intl.DateTimeFormat(i18n.language, { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' });
  const heading = (g: RunDayGroup) => (g.kind === 'today' ? t('ai.bots.manage.today') : g.kind === 'yesterday' ? t('ai.bots.manage.yesterday') : dateFmt.format(g.day));

  if (runs.length === 0) return <Empty>{t('ai.bots.noRuns')}</Empty>;

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center gap-2">
        {!del.seen && <NewDot title={t('nav.newFeature')} />}
        <Dropdown
          controlSize="sm"
          ariaLabel={t('ai.bots.manage.site')}
          value={effective.site}
          onChange={(site) => set({ site })}
          options={[{ value: '', label: t('ai.bots.manage.allSites') }, ...facets.sites.map((s) => ({ value: s.name, label: s.hostname, dir: 'ltr' as const }))]}
        />
        <Dropdown
          controlSize="sm"
          ariaLabel={t('ai.bots.manage.bot')}
          value={effective.bot}
          onChange={(bot) => set({ bot: bot as BotId | '' })}
          options={[{ value: '', label: t('ai.bots.manage.allBots') }, ...facets.bots.map((b) => ({ value: b, label: botDef(b).name }))]}
        />
        <SegmentedControl<RunRange>
          aria-label={t('ai.bots.manage.range')}
          value={effective.range}
          onChange={(range) => set({ range })}
          options={RANGES.map((r) => ({ value: r, label: t(`ai.bots.manage.ranges.${r}`) }))}
        />
        <Button size="sm" onClick={() => set({ sort: effective.sort === 'newest' ? 'oldest' : 'newest' })} aria-label={t('ai.bots.manage.sort')}>
          <Icon name="sort" size={13} />
          {effective.sort === 'newest' ? t('ai.bots.manage.newest') : t('ai.bots.manage.oldest')}
        </Button>
        {/* A disabled button gets no hover, so the reason is written next to it, not in a title. */}
        <div className="ms-auto flex flex-wrap items-center justify-end gap-2">
          {clearable.length === 0 && (
            <span id="runs-nothing-to-clear" className="text-xs text-text-muted">
              {t('ai.bots.manage.nothingToClear')}
            </span>
          )}
          <Button
            size="sm"
            disabled={clearable.length === 0}
            aria-describedby={clearable.length === 0 ? 'runs-nothing-to-clear' : undefined}
            onClick={() => del.clear(shown)}
          >
            <Icon name="trash" size={13} />
            {isFilterActive(effective) ? t('ai.bots.manage.clearShown') : t('ai.bots.manage.clear')}
          </Button>
        </div>
      </div>

      {shown.length === 0 ? (
        <Empty
          action={
            <Button
              size="sm"
              onClick={() => {
                del.markSeen();
                setFilter(DEFAULT_RUN_FILTER);
              }}
            >
              {t('ai.bots.manage.reset')}
            </Button>
          }
        >
          {t('ai.bots.manage.noMatch')}
        </Empty>
      ) : (
        groups.map((g) => (
          <section key={g.day} className="flex flex-col gap-2">
            <h3 className="px-1 text-sm font-semibold text-foreground">{heading(g)}</h3>
            <RunsList
              runs={g.runs}
              onOpen={onOpen}
              time="clock"
              actions={{ onDelete: (r) => del.remove(r), blockedReason: del.blockedReason }}
            />
          </section>
        ))
      )}
      {del.dialog}
    </div>
  );
}
