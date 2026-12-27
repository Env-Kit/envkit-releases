import { memo, useMemo, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { ServiceLogo } from '@/components/ServiceLogo';
import { SiteIcon } from '@/components/SiteIcon';
import { OverflowMenu, type OverflowMenuItem } from '@/components/ui/OverflowMenu';
import { Hint, IconButton } from '@/components/ui/primitives';
import {
  holdOrder,
  processTree,
  serviceLogoId,
  servicePageId,
  siteParts,
  siteSplit,
  type SitePart,
} from '@/lib/process-monitor-view';
import { formatBytes, formatCpu } from '@/lib/site-usage';
import type { Site } from '@/lib/types';
import { cn } from '@/lib/utils';
import { sleepBlocker } from '@shared/site-sleep-rules';
import type { MonitorGroup, MonitorPartKind, MonitorProcess } from '@shared/process-monitor-types';
import { toggleId, type MonitorNames } from './names';
import { canRestartPart, partEnding, type MonitorActions } from './use-monitor-actions';

export const NUM = 'tabular-nums text-end';

/** Chevron and logo, name, memory, CPU, menu: the header and every row share it. */
export const ROW_GRID = 'grid grid-cols-[auto_minmax(0,1fr)_6rem_4.5rem] items-center gap-x-4';

/** One colour per kind of part, always the same one (the text beside it says what it is). */
const PART_COLOR: Record<MonitorPartKind, string> = {
  dev: 'var(--chart-1)',
  queue: 'var(--chart-2)',
  horizon: 'var(--chart-2)',
  reverb: 'var(--chart-3)',
  custom: 'var(--chart-4)',
  octane: 'var(--chart-5)',
  php: 'color-mix(in oklab, var(--text-secondary) 85%, transparent)',
  scheduler: 'color-mix(in oklab, var(--text-secondary) 60%, transparent)',
  script: 'color-mix(in oklab, var(--text-secondary) 40%, transparent)',
};

function Swatch({ kind }: { kind: MonitorPartKind }) {
  return <span aria-hidden="true" className="inline-block size-2 shrink-0 rounded-[2px]" style={{ backgroundColor: PART_COLOR[kind] }} />;
}

/** The items in their shown order: held while the user is on the list (`isHeld`), else as given. */
function useHeldOrder<T>(items: readonly T[], keyOf: (item: T) => string, isHeld: () => boolean): T[] {
  const shown = useRef<string[]>([]);
  return useMemo(() => {
    const next = items.map(keyOf);
    const order = shown.current.length > 0 && isHeld() ? holdOrder(shown.current, next) : next;
    shown.current = order;
    const byKey = new Map(items.map((i) => [keyOf(i), i]));
    return order.map((k) => byKey.get(k)!);
  }, [items, keyOf, isHeld]);
}

const pidOf = (p: MonitorProcess) => String(p.pid);
const partKeyOf = (p: SitePart) => p.key;

interface PanelProps {
  group: MonitorGroup;
  cpuReady: boolean;
  names: MonitorNames;
  actions: MonitorActions;
  isHeld: () => boolean;
}

function ProcessRows({ group, processes, part, cpuReady, names, actions, isHeld }: PanelProps & { processes: readonly MonitorProcess[]; part?: SitePart }) {
  const { t } = useTranslation();
  const held = useHeldOrder(processes, pidOf, isHeld);
  const rows = useMemo(() => processTree(held), [held]);
  return rows.map(({ process: p, depth }) => {
    const name = p.name || '—';
    const role = names.role(p.role);
    return (
      <tr key={p.pid} className="border-t border-border/60">
        <td className="max-w-0 py-1 pe-3" style={{ paddingInlineStart: `${(part ? 1 : 0) + Math.min(depth, 6)}rem` }}>
          <span className="flex min-w-0 items-baseline gap-2">
            <span className="truncate font-mono text-xs text-foreground" title={p.name}>
              {name}
            </span>
            {role && <span className="truncate text-xs text-text-secondary">{role}</span>}
          </span>
        </td>
        <td className={cn(NUM, 'py-1 font-mono text-xs text-text-secondary')}>{p.pid}</td>
        <td className={cn(NUM, 'py-1 ps-4 text-foreground')}><bdi>{formatBytes(p.rssBytes)}</bdi></td>
        <td className={cn(NUM, 'py-1 ps-4 text-text-secondary')}><bdi>{cpuReady ? formatCpu(p.cpuPercent) : '—'}</bdi></td>
        <td className="h-9 py-1 text-end">
          {p.end === 'ok' && p.started && (
            <IconButton
              size="xs"
              tone="danger"
              className="border-transparent bg-transparent"
              label={t('monitor.act.endOne', { name, pid: p.pid })}
              onClick={() => actions.endProcess(group, p, part)}
            >
              <Icon name="dismiss" size={14} />
            </IconButton>
          )}
        </td>
      </tr>
    );
  });
}

/** One part of a site: its name and numbers, its own Restart and Stop, its processes under it. */
function PartRows({ part, ...rest }: PanelProps & { part: SitePart }) {
  const { t } = useTranslation();
  const { group, names, actions, cpuReady } = rest;
  const name = names.part(part);
  const ending = partEnding(part.unit);
  return (
    <tbody>
      <tr className="border-t border-border">
        <th scope="rowgroup" colSpan={2} className="py-1.5 text-start font-normal">
          <span className="flex min-w-0 items-center gap-2">
            <Swatch kind={part.kind} />
            <span className="truncate text-sm font-medium text-foreground">{name}</span>
            <span className="shrink-0 text-xs text-text-muted">{t('monitor.processCount', { count: part.processes.length })}</span>
            <span className="ms-auto flex shrink-0 items-center gap-1">
              {canRestartPart(part.unit) && (
                <IconButton size="xs" label={t('monitor.act.restartOne', { name })} onClick={() => actions.restartPart(group.label, part)}>
                  <Icon name="refresh" size={14} />
                </IconButton>
              )}
              {ending && (
                <IconButton
                  size="xs"
                  label={t(ending === 'stop' ? 'monitor.act.stopOne' : 'monitor.act.turnOffOne', { name })}
                  onClick={() => actions.endPart(group.label, part)}
                >
                  <Icon name={ending === 'stop' ? 'stop' : 'power'} size={14} />
                </IconButton>
              )}
            </span>
          </span>
        </th>
        <td className={cn(NUM, 'py-1.5 ps-4 font-medium text-foreground')}><bdi>{formatBytes(part.rssBytes)}</bdi></td>
        <td className={cn(NUM, 'py-1.5 ps-4 text-text-secondary')}><bdi>{cpuReady ? formatCpu(part.cpuPercent) : '—'}</bdi></td>
        <td />
      </tr>
      <ProcessRows {...rest} processes={part.processes} part={part} />
    </tbody>
  );
}

function Panel(props: PanelProps) {
  const { t } = useTranslation();
  const { group, isHeld } = props;
  const site = group.kind === 'site';
  const parts = useMemo(() => (site ? siteParts(group) : []), [site, group]);
  const ordered = useHeldOrder(parts, partKeyOf, isHeld);
  return (
    <>
      <table className="w-full table-fixed text-sm">
        {/* Memory, CPU and the last column line up with the group row's (6rem / 4.5rem / 2rem, 1rem gaps). */}
        <colgroup>
          <col />
          <col className="w-20" />
          <col className="w-[7rem]" />
          <col className="w-[5.5rem]" />
          <col className="w-10" />
        </colgroup>
        <thead className="text-xs text-text-muted">
          <tr>
            <th scope="col" className="py-1.5 text-start font-medium">{t('monitor.col.process')}</th>
            <th scope="col" className={cn(NUM, 'py-1.5 font-medium')}>{t('monitor.col.pid')}</th>
            <th scope="col" className={cn(NUM, 'py-1.5 font-medium')}>{t('monitor.col.memory')}</th>
            <th scope="col" className={cn(NUM, 'py-1.5 font-medium')}>{t('monitor.col.cpu')}</th>
            <td />
          </tr>
        </thead>
        {site ? (
          ordered.map((part) => <PartRows key={part.key} {...props} part={part} />)
        ) : (
          <tbody>
            <ProcessRows {...props} processes={group.processes} />
          </tbody>
        )}
      </table>
      {site && <Hint className="mt-2 max-w-[70ch] text-xs">{t('monitor.sharedNote')}</Hint>}
    </>
  );
}

/** A site's parts at a glance: how much each kind takes, as one bar and in words. */
function Split({ group, share, cpuReady, names }: { group: MonitorGroup; share: number; cpuReady: boolean; names: MonitorNames }) {
  const { t } = useTranslation();
  const items = useMemo(() => siteSplit(siteParts(group)), [group]);
  return (
    <>
      <span className="mt-1.5 flex h-1.5 w-full overflow-hidden rounded-full bg-border/60" aria-hidden="true">
        <span className="flex h-full gap-px" style={{ width: `${share * 100}%` }}>
          {items.map((i) => (
            <span key={i.key} className="h-full min-w-px" style={{ flexGrow: Math.max(i.rssBytes, 1), flexBasis: 0, backgroundColor: PART_COLOR[i.kind] }} />
          ))}
        </span>
      </span>
      <span className="mt-1.5 flex flex-wrap gap-x-5 gap-y-1 text-xs">
        {items.map((i) => {
          const name = names.split(i);
          const size = formatBytes(i.rssBytes);
          const cpu = cpuReady ? formatCpu(i.cpuPercent) : '—';
          const processes = t('monitor.processCount', { count: i.processCount });
          return (
            <span key={i.key} className="inline-flex min-w-0 max-w-full items-center gap-1.5">
              <span className="sr-only">{t('monitor.part.split', { name, size, cpu, processes })}</span>
              <Swatch kind={i.kind} />
              <span aria-hidden="true" className="truncate text-text-secondary">{name}</span>
              <bdi aria-hidden="true" className="shrink-0 font-medium tabular-nums text-foreground">{size}</bdi>
              <span aria-hidden="true" className="shrink-0 tabular-nums text-text-muted"><bdi>{cpu}</bdi> · {processes}</span>
            </span>
          );
        })}
      </span>
    </>
  );
}

/** What the row reads of a site: small and stable, so the status poll doesn't re-render every row. */
export type RowSite = Pick<Site, 'name' | 'root' | 'framework' | 'stack' | 'nodeStack' | 'asleep' | 'enabled' | 'custom_config'>;

function GroupIcon({ group, site }: { group: MonitorGroup; site: RowSite | undefined }) {
  if (group.kind === 'site' && site) return <SiteIcon site={site} size={22} />;
  if (group.kind === 'service') {
    const id = serviceLogoId(group.id);
    return <ServiceLogo id={id === 'mysql' && group.label.startsWith('MySQL') ? 'mysql-oracle' : id} size={22} />;
  }
  return <Icon name={group.kind === 'site' ? 'navSites' : group.kind === 'app' ? 'box' : 'layers'} size={18} className="text-text-secondary" />;
}

function useMenu(group: MonitorGroup, site: RowSite | undefined, actions: MonitorActions): OverflowMenuItem[] {
  const { t } = useTranslation();
  if (group.kind === 'site') {
    const items: OverflowMenuItem[] = [
      { id: 'open', label: t('monitor.act.openSite'), icon: 'external', onSelect: () => actions.openSite(group.label) },
      { id: 'logs', label: t('monitor.act.openLogs'), icon: 'log', onSelect: () => actions.openSite(group.label, 'logs') },
    ];
    if (site && !site.asleep) {
      const why = sleepBlocker(site);
      items.push({
        id: 'sleep',
        label: t('sites.sleep.putToSleep'),
        icon: 'moon',
        disabled: why !== null,
        hint: why === 'custom-vhost' ? t('sites.sleep.unavailableCustomVhost') : why === 'disabled' ? t('sites.sleep.unavailableDisabled') : undefined,
        onSelect: () => actions.sleep(group.label),
      });
    }
    return items;
  }
  if (group.kind !== 'service' || servicePageId(group) === null) return [];
  return [
    { id: 'restart', label: t('monitor.act.restart'), icon: 'refresh', onSelect: () => actions.restartService(group) },
    { id: 'stop', label: t('monitor.act.stop'), icon: 'stop', danger: group.database || group.web, onSelect: () => actions.stopService(group) },
    { id: 'open', label: t('monitor.act.openService'), icon: 'external', onSelect: () => actions.openService(group) },
  ];
}

/** One service / site / app row; memoized so an unchanged group skips the tick. */
export const GroupRow = memo(function GroupRow({
  group,
  site,
  share,
  heaviest,
  cpuReady,
  expanded,
  onToggle,
  names,
  actions,
  isHeld,
}: Omit<PanelProps, 'group'> & {
  group: MonitorGroup;
  site: RowSite | undefined;
  /** Its memory beside the heaviest row's (0..1), rounded so a few KB more keep the memo. */
  share: number;
  heaviest: boolean;
  expanded: boolean;
  onToggle: (id: string) => void;
}) {
  const { t } = useTranslation();
  const label = names.group(group);
  const id = toggleId(group.id);
  const panelId = `${id}-panel`;
  const menu = useMenu(group, site, actions);
  // An older engine names no parts on a site's processes: the plain bar then.
  const split = group.kind === 'site';
  return (
    <li>
      <div className="flex items-start gap-x-2 rounded-md px-2 transition-colors hover:bg-surface/60">
        <button
          type="button"
          id={id}
          aria-expanded={expanded}
          aria-controls={expanded ? panelId : undefined}
          onClick={() => onToggle(group.id)}
          className={cn(ROW_GRID, 'min-w-0 flex-1 rounded-md py-2.5 text-start focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60')}
        >
          <span className="flex items-center gap-2.5 self-start pt-0.5 text-text-secondary">
            <Icon name="chevronDown" size={14} className={cn('transition-transform', !expanded && 'ltr:-rotate-90 rtl:rotate-90')} />
            <span className="grid w-6 place-items-center" aria-hidden="true">
              <GroupIcon group={group} site={site} />
            </span>
          </span>
          <span className="min-w-0">
            <span className="flex min-w-0 items-baseline gap-2">
              <span className="truncate text-sm font-medium text-foreground">{label}</span>
              <span className="shrink-0 text-xs text-text-muted">
                {t(`monitor.kind.${group.kind}`)} · {t('monitor.processCount', { count: group.processes.length })}
              </span>
              {heaviest && <span className="shrink-0 rounded border border-border px-1.5 text-2xs font-medium text-text-secondary">{t('monitor.heaviest')}</span>}
            </span>
            {split ? (
              <Split group={group} share={share} cpuReady={cpuReady} names={names} />
            ) : (
              <span className="mt-1.5 block h-1.5 w-full overflow-hidden rounded-full bg-border/60" aria-hidden="true">
                <span className="block h-full bg-text-secondary/50" style={{ width: `${share * 100}%` }} />
              </span>
            )}
          </span>
          <span className={cn(NUM, 'self-start text-sm font-medium text-foreground')}>
            <span className="sr-only">{t('monitor.col.memory')}: </span>
            <bdi>{formatBytes(group.rssBytes)}</bdi>
          </span>
          <span className={cn(NUM, 'self-start text-sm text-text-secondary')}>
            <span className="sr-only">{t('monitor.col.cpu')}: </span>
            <bdi>{cpuReady ? formatCpu(group.cpuPercent) : '—'}</bdi>
          </span>
        </button>
        <span className="w-8 shrink-0 py-1.5">
          {menu.length > 0 && <OverflowMenu items={menu} size="sm" label={t('monitor.act.more', { name: label })} className="border-transparent bg-transparent" />}
        </span>
      </div>
      {expanded && (
        <div id={panelId} role="region" aria-labelledby={id} className="pb-3 ps-[4.5rem] pe-2">
          <Panel group={group} cpuReady={cpuReady} names={names} actions={actions} isHeld={isHeld} />
        </div>
      )}
    </li>
  );
});
