import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate } from 'react-router-dom';
import { Button, Hint, Input, Section, StatusPill } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { ActionBar, type ActionBarItem } from '@/components/ui/ActionBar';
import { ServiceLogoTile } from '@/components/ServiceLogo';
import { dbTargetKey, type DbTarget } from '@/lib/databases-cache';
import { dbServerMeta, dbViewPath } from '@/lib/databases-view';
import { useStore } from '@/lib/store';
import type { DbEngineDetails } from '@shared/ipc';
import {
  adminUiItems,
  notReadyText,
  serverLogoId,
  serverStatus,
  useServerActions,
  useServerSetup,
  type DbServer,
} from './server-actions';

interface DetailsProps {
  onDetails: (d: DbEngineDetails) => void;
  reloadEngine: (t: DbTarget) => Promise<void>;
}

/** Every server at a glance, plus a quick "create a database" on any running one. */
export function DatabasesOverview({
  servers,
  loading,
  ...detailsProps
}: { servers: DbServer[]; loading: ReadonlySet<string> } & DetailsProps) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-4">
      <Section title={t('databases.servers')}>
        <ul className="-my-3 flex flex-col divide-y divide-border">
          {servers.map((server) => (
            <ServerRow
              key={dbTargetKey(server)}
              server={server}
              loading={loading.has(dbTargetKey(server))}
              {...detailsProps}
            />
          ))}
        </ul>
      </Section>
      <QuickCreate servers={servers} {...detailsProps} />
    </div>
  );
}

function ServerRow({ server, loading, ...detailsProps }: { server: DbServer; loading: boolean } & DetailsProps) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const { status, config } = useStore();
  const actions = useServerActions(server, detailsProps);
  const setup = useServerSetup(server);
  const state = serverStatus(server, t);
  const meta = dbServerMeta(status, config, server);
  const manage = () => navigate(dbViewPath(server.engine, server.instance));

  const items: ActionBarItem[] = [];
  if (!server.installed) {
    items.push({
      id: 'install',
      label: setup.label,
      icon: setup.icon,
      variant: setup.icon === 'play' ? 'primary' : undefined,
      priority: 20,
      busy: setup.busy,
      onSelect: setup.run,
    });
  } else if (!server.running) {
    items.push({
      id: 'start',
      label: t('common.start'),
      icon: 'play',
      variant: 'primary',
      priority: 20,
      busy: actions.starting,
      onSelect: actions.start,
    });
  } else {
    items.push(...adminUiItems(server, actions.openAdmin, t, undefined, actions.openingAdmin));
  }
  items.push({
    id: 'manage',
    label: t('databases.manage'),
    hint: t('databases.manageHint', { engine: server.label }),
    icon: 'chevronRight',
    priority: 30,
    group: 'manage',
    onSelect: manage,
  });

  // Redis has no database list — its page shows its own numbers.
  const count = !server.running || server.engine === 'redis'
    ? null
    : loading && server.databases.length === 0 && !server.error
      ? '…'
      : String(server.databases.length);

  return (
    <li className="flex items-start gap-3 py-3">
      <ServiceLogoTile id={serverLogoId(server)} size={44} title={server.label} className="mt-0.5" />
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <div className="flex min-w-0 items-center gap-3">
          <div className="flex min-w-0 items-center gap-2">
            <h3 className="truncate text-sm font-semibold text-foreground">{server.label}</h3>
            <StatusPill state={state.state} className="shrink-0">
              {state.label}
            </StatusPill>
          </div>
          <ActionBar label={server.label} align="end" items={items} />
        </div>
        {server.installed ? (
          <dl className="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-text-secondary">
            {meta.version && <MetaItem label={t('databases.version')} value={meta.version} />}
            {meta.port && <MetaItem label={t('databases.port')} value={meta.port} />}
            {count !== null && <MetaItem label={t('databases.databases')} value={count} />}
          </dl>
        ) : (
          <p className="text-xs text-text-muted">{notReadyText(server, t)}</p>
        )}
        {server.running && server.error && (
          <p className="truncate text-xs text-danger" title={server.error}>
            {server.error}
          </p>
        )}
      </div>
    </li>
  );
}

export function MetaItem({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-center gap-1.5">
      <dt className="text-text-muted">{label}</dt>
      <dd className="font-mono text-foreground" dir="ltr">
        {value}
      </dd>
    </div>
  );
}

/** Pick a running server from a select (a known set), type a name, create. */
function QuickCreate({ servers, ...detailsProps }: { servers: DbServer[] } & DetailsProps) {
  const { t } = useTranslation();
  const running = servers.filter((s) => s.installed && s.running && s.engine !== 'redis');
  const [key, setKey] = useState('');
  const [name, setName] = useState('');
  const selected = running.find((s) => dbTargetKey(s) === key) ?? running[0];

  // Keep the choice valid when the running set changes.
  useEffect(() => {
    if (selected && dbTargetKey(selected) !== key) setKey(dbTargetKey(selected));
  }, [selected, key]);

  return (
    <Section title={t('databases.quickCreate')}>
      {selected ? (
        <QuickCreateForm
          // Remount per server so the action hook always targets the chosen one.
          key={dbTargetKey(selected)}
          server={selected}
          running={running}
          onServer={setKey}
          name={name}
          onName={setName}
          {...detailsProps}
        />
      ) : (
        <Hint>{t('databases.noRunningServers')}</Hint>
      )}
    </Section>
  );
}

function QuickCreateForm({
  server,
  running,
  onServer,
  name,
  onName,
  ...detailsProps
}: {
  server: DbServer;
  running: DbServer[];
  onServer: (key: string) => void;
  name: string;
  onName: (name: string) => void;
} & DetailsProps) {
  const { t } = useTranslation();
  const { create, creating } = useServerActions(server, detailsProps);
  const submit = async () => {
    const trimmed = name.trim();
    if (!trimmed) return;
    if (await create(trimmed)) onName('');
  };
  return (
    <form
      className="flex flex-wrap items-center gap-2"
      onSubmit={(e) => {
        e.preventDefault();
        void submit();
      }}
    >
      <Dropdown
        controlSize="sm"
        ariaLabel={t('databases.server')}
        value={dbTargetKey(server)}
        onChange={onServer}
        className="w-full sm:w-64"
        options={running.map((s) => ({ value: dbTargetKey(s), label: s.label }))}
      />
      <Input
        controlSize="sm"
        value={name}
        onChange={(e) => onName(e.target.value)}
        placeholder={t('databases.createPlaceholder')}
        aria-label={t('databases.createPlaceholder')}
        className="min-w-40 flex-1"
      />
      <Button size="sm" variant="primary" type="submit" busy={creating} disabled={!name.trim()}>
        {t('databases.create')}
      </Button>
    </form>
  );
}
