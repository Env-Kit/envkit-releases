import { memo, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Link, useNavigate } from 'react-router-dom';
import { Icon } from '@/components/Icon';
import { ServiceLogo } from '@/components/ServiceLogo';
import { OverflowMenu, type OverflowMenuItem } from '@/components/ui/OverflowMenu';
import { Button, Empty, IconButton, Panel, buttonClass } from '@/components/ui/primitives';
import type { ServiceRowModel, ServiceState } from '@/lib/dashboard-model';
import { cn } from '@/lib/utils';
import { portConflict } from '@/lib/port-conflict';
import { PortHeldCard } from '@/components/services/PortHeld';
import { PortChips } from '@/components/PortChips';
import { NodeTile } from './NodeTile';
import { StateMark, useStateLabel } from './StateMark';

export interface ServiceTableHandlers {
  onStart: (row: ServiceRowModel) => void;
  onStop: (row: ServiceRowModel) => void;
  onOpenLog: (row: ServiceRowModel) => void;
  onDismiss: (row: ServiceRowModel) => void;
}

const STATE_PILL: Record<ServiceState, string> = {
  running: 'bg-success/10 text-success ring-success/25',
  starting: 'bg-warning/10 text-warning ring-warning/25',
  error: 'bg-danger/10 text-danger ring-danger/25',
  stopped: 'bg-surface-raised/50 text-text-muted ring-border',
  notSetUp: 'bg-surface-raised/50 text-text-muted ring-border',
};

const DATABASE_IDS = new Set(['mysql', 'postgres', 'mongodb', 'redis']);

/** Tile glow follows the drawn product. The mysql service id is MariaDB unless the row's logo is the Oracle dolphin. */
function tileId(row: { id: string; logoId: string }): string {
  if (row.logoId === 'mysql-oracle') return 'mysql';
  if (row.logoId === 'mysql') return 'mariadb';
  return row.id;
}

const linkClass =
  'flex items-center gap-1 rounded-sm text-xs font-medium text-text-secondary transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60';

/** State as a tinted pill: mark + word, so it never relies on colour alone. */
function StatePill({ state }: { state: ServiceState }) {
  const stateLabel = useStateLabel();
  return (
    <span className={cn('inline-flex items-center gap-1.5 rounded-full py-0.5 ps-2 pe-2.5 text-xs font-medium ring-1 ring-inset', STATE_PILL[state])}>
      <StateMark state={state} />
      {stateLabel(state)}
    </span>
  );
}

/**
 * One service: selecting the row fills the panel; Start/Stop and the overflow
 * menu act in place. memo'd — the 4s poll re-renders the page, and an
 * unchanged row should not.
 */
const Row = memo(function Row({
  row,
  selected,
  onSelect,
  handlers,
}: {
  row: ServiceRowModel;
  selected: boolean;
  onSelect: (id: string) => void;
  handlers: ServiceTableHandlers;
}) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const running = row.state === 'running';
  const failed = row.state === 'error';
  const conflict = failed ? portConflict(row.reason) : null;
  const menu: OverflowMenuItem[] = [
    { id: 'log', label: t('dashboard.openLog'), icon: 'log', onSelect: () => handlers.onOpenLog(row) },
    { id: 'settings', label: t('dashboard.services.settings'), icon: 'settings', onSelect: () => navigate(`/services/${row.id}`) },
  ];
  if (row.dismissible) menu.push({ id: 'dismiss', label: t('common.dismissError'), icon: 'dismiss', onSelect: () => handlers.onDismiss(row) });

  return (
    <tr
      onClick={() => onSelect(row.id)}
      className={cn(
        'cursor-pointer border-t border-border/60 transition-colors',
        'hover:bg-surface/60',
        selected && 'bg-primary/[0.06] hover:bg-primary/[0.08]',
        failed && !selected && 'bg-danger/[0.04]',
      )}
    >
      <td className="overflow-hidden py-2.5 ps-5 pe-3">
        <button
          type="button"
          aria-pressed={selected}
          onClick={(e) => {
            e.stopPropagation();
            onSelect(row.id);
          }}
          className="flex w-full min-w-0 items-center gap-3 rounded-md text-start focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
        >
          <NodeTile id={tileId(row)} size={32}>
            <ServiceLogo id={row.logoId} size={20} title={row.name} />
          </NodeTile>
          <span className="flex min-w-0 flex-col">
            <span className="truncate text-sm font-semibold tracking-[-0.01em] text-foreground">{row.name}</span>
            {failed && (
              <span className="line-clamp-1 text-xs text-danger" title={row.reason}>
                {conflict
                  ? t('dashboard.portTaken')
                  : row.reason || t('dashboard.failedNoReason')}
              </span>
            )}
          </span>
        </button>
      </td>
      <td className="hidden px-3 py-2.5 whitespace-nowrap @lg:table-cell">
        <StatePill state={row.state} />
      </td>
      <td className="hidden px-3 py-2.5 whitespace-nowrap @xl:table-cell">
        <PortChips port={running ? row.port : null} />
      </td>
      <td className="py-2.5 ps-3 pe-4" onClick={(e) => e.stopPropagation()}>
        <div className="flex items-center justify-end gap-1">
          {running ? (
            <IconButton size="sm" tone="danger" label={t('dashboard.services.stopName', { name: row.name })} onClick={() => handlers.onStop(row)}>
              <Icon name="stop" size={14} />
            </IconButton>
          ) : (
            <IconButton
              size="sm"
              tone="primary"
              busy={row.state === 'starting'}
              label={failed ? t('dashboard.retry') : t('dashboard.services.startName', { name: row.name })}
              onClick={() => handlers.onStart(row)}
            >
              <Icon name={failed ? 'refresh' : 'play'} size={14} />
            </IconButton>
          )}
          <OverflowMenu size="sm" label={t('dashboard.services.more', { name: row.name })} items={menu} />
        </div>
      </td>
    </tr>
  );
});

function Fact({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex items-baseline justify-between gap-4 border-t border-border/60 py-2 first:border-t-0">
      <dt className="text-xs text-text-muted">{label}</dt>
      <dd className="min-w-0 truncate text-end">{children}</dd>
    </div>
  );
}

/** The selected service: what it is, how it's configured, and what to do with it. */
function ServicePanel({ row, siteCount, isWebServer, handlers }: { row: ServiceRowModel; siteCount: number; isWebServer: boolean; handlers: ServiceTableHandlers }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const running = row.state === 'running';
  const failed = row.state === 'error';
  const mono = 'font-mono text-xs text-foreground';
  const conflict = failed ? portConflict(row.reason) : null;

  return (
    <div className="flex min-w-0 flex-col gap-5 p-5">
      <div className="flex min-w-0 items-start gap-4">
        <NodeTile id={tileId(row)} size={56}>
          <ServiceLogo id={row.logoId} size={34} title={row.name} />
        </NodeTile>
        <div className="flex min-w-0 flex-col gap-1">
          <h3 className="truncate text-lg font-semibold tracking-[-0.015em] text-foreground">{row.name}</h3>
          <StatePill state={row.state} />
        </div>
      </div>

      {failed && conflict && <PortHeldCard row={row} conflict={conflict} onRetry={() => handlers.onStart(row)} />}
      {failed && !conflict && (
        <p className="rounded-lg bg-danger/5 px-3 py-2 text-xs break-words text-danger ring-1 ring-inset ring-danger/25">
          {row.reason || t('dashboard.failedNoReason')}
        </p>
      )}

      <div>
        <h4 className="mb-1 text-sm font-semibold text-foreground">{t('dashboard.services.configuration')}</h4>
        <dl className="flex flex-col">
          <Fact label={t('dashboard.services.col.version')}>
            <span dir="ltr" className={mono}>{row.version ?? '—'}</span>
          </Fact>
          <Fact label={t('dashboard.services.col.port')}>
            <PortChips port={row.port} />
          </Fact>
          {isWebServer && (
            <Fact label={t('nav.sites')}>
              <Link to="/sites" className="text-xs tabular-nums text-foreground hover:text-primary">
                {siteCount}
              </Link>
            </Fact>
          )}
        </dl>
      </div>

      <div className="flex flex-wrap gap-2">
        <Button size="sm" variant="ghost" onClick={() => handlers.onOpenLog(row)}>
          <Icon name="log" size={14} />
          {t('dashboard.openLog')}
        </Button>
        <Button size="sm" variant="ghost" onClick={() => navigate(`/services/${row.id}`)}>
          <Icon name="settings" size={14} />
          {t('dashboard.services.settings')}
        </Button>
        {row.id === 'mailpit' && running && (
          <Button size="sm" variant="ghost" onClick={() => navigate('/mailpit')}>
            <Icon name="mail" size={14} />
            {t('dashboard.services.openInbox')}
          </Button>
        )}
        {DATABASE_IDS.has(row.id) && running && (
          <Button size="sm" variant="ghost" onClick={() => navigate('/databases')}>
            <Icon name="navDatabases" size={14} />
            {t('dashboard.services.openDatabases')}
          </Button>
        )}
        {running ? (
          <Button size="sm" variant="danger" onClick={() => handlers.onStop(row)}>
            <Icon name="stop" size={14} />
            {t('dashboard.services.stopName', { name: row.name })}
          </Button>
        ) : conflict ? null : (
          <Button size="sm" variant="primary" busy={row.state === 'starting'} onClick={() => handlers.onStart(row)}>
            <Icon name={failed ? 'refresh' : 'play'} size={14} />
            {failed ? t('dashboard.retry') : t('dashboard.services.startName', { name: row.name })}
          </Button>
        )}
      </div>
    </div>
  );
}

/**
 * The Dashboard's services: a table of every installed service (state, port,
 * start/stop) beside a panel for the selected one. Failures sort
 * first, so a broken service is what the panel opens on.
 */
export const ServiceTable = memo(function ServiceTable({
  rows,
  notInstalled,
  siteCount,
  webId,
  handlers,
  installedCount = rows.length,
}: {
  /** The rows listed (hidden services left out). */
  rows: ServiceRowModel[];
  /** Every installed service, hidden ones too: the heading's count describes the stack. */
  installedCount?: number;
  /** Catalog services that aren't installed — quiet links to install them. */
  notInstalled: Array<{ id: string; name: string }>;
  siteCount: number;
  webId: string;
  handlers: ServiceTableHandlers;
}) {
  const { t } = useTranslation();
  const [picked, setPicked] = useState<string | null>(null);
  const selected = rows.find((r) => r.id === picked) ?? rows[0];
  const extra = notInstalled.slice(0, 5);
  const more = notInstalled.length - extra.length;

  return (
    <Panel flush aria-labelledby="home-services" className="@container">
      <div className="flex items-center justify-between gap-3 px-5 py-4">
        <h2 id="home-services" className="flex items-baseline gap-2.5 text-base font-semibold text-foreground">
          {t('nav.services')}
          {installedCount > 0 && (
            <span className="text-sm font-normal text-text-muted">{t('dashboard.services.installed', { count: installedCount })}</span>
          )}
        </h2>
        <Link to="/services" className={cn(linkClass, 'text-text-secondary hover:text-foreground')}>
          {t('dashboard.health.manage')}
          <Icon name="chevronRight" size={12} className="rtl:rotate-180" aria-hidden />
        </Link>
      </div>

      {rows.length === 0 && installedCount > 0 ? (
        <Empty align="start" className="mx-5 mb-5 py-5">
          <p className="text-text-secondary">{t('services.hiddenAll')}</p>
        </Empty>
      ) : rows.length === 0 ? (
        <Empty align="start" className="mx-5 mb-5 py-5">
          <p className="text-text-secondary">{t('dashboard.services.empty')}</p>
          <Link
            to="/services"
            className={buttonClass('primary', 'sm')}
          >
            <Icon name="download" size={14} />
            {t('dashboard.services.install')}
          </Link>
        </Empty>
      ) : (
        <div className="grid border-t border-border/60 @4xl:grid-cols-[minmax(0,1fr)_21rem]">
          <div className="min-w-0">
            <table className="w-full table-fixed border-collapse">
              <thead>
                <tr className="text-start text-xs font-medium text-text-muted">
                  <th scope="col" className="py-2.5 ps-5 pe-3 text-start font-medium">{t('dashboard.services.col.service')}</th>
                  <th scope="col" className="hidden w-36 px-3 py-2.5 text-start font-medium @lg:table-cell">{t('dashboard.services.col.status')}</th>
                  <th scope="col" className="hidden w-40 px-3 py-2.5 text-start font-medium @xl:table-cell">{t('dashboard.services.col.port')}</th>
                  <th scope="col" className="w-24 py-2.5 ps-3 pe-4">
                    <span className="sr-only">{t('dashboard.services.col.actions')}</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {rows.map((row) => (
                  <Row key={row.id} row={row} selected={row.id === selected?.id} onSelect={setPicked} handlers={handlers} />
                ))}
              </tbody>
            </table>
            {extra.length > 0 && (
              <div className="flex flex-wrap items-center gap-2 border-t border-border/60 px-5 py-3 text-xs text-text-muted">
                <span className="me-1">{t('dashboard.services.notInstalled')}</span>
                {extra.map((svc) => (
                  <Link
                    key={svc.id}
                    to={`/services/${svc.id}`}
                    title={t('dashboard.services.installName', { name: svc.name })}
                    className="group inline-flex items-center gap-1.5 rounded-full bg-surface/60 py-1 ps-1.5 pe-2 text-text-secondary ring-1 ring-inset ring-border transition-colors hover:text-foreground hover:ring-primary/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
                  >
                    <ServiceLogo id={svc.id} size={14} title={svc.name} />
                    {svc.name}
                    <Icon name="plus" size={11} className="text-text-muted transition-colors group-hover:text-primary" aria-hidden />
                  </Link>
                ))}
                {more > 0 && (
                  <Link to="/services" className="text-text-secondary hover:text-primary">
                    {t('dashboard.services.moreCount', { count: more })}
                  </Link>
                )}
              </div>
            )}
          </div>
          {selected && (
            <aside
              aria-label={selected.name}
              className="min-w-0 border-t border-border/60 bg-background/30 @4xl:border-s @4xl:border-t-0"
            >
              <ServicePanel row={selected} siteCount={siteCount} isWebServer={selected.id === webId} handlers={handlers} />
            </aside>
          )}
        </div>
      )}
    </Panel>
  );
});
