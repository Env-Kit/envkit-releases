import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Skeleton, SkeletonGroup } from '@/components/ui/Skeleton';
import { useTranslation } from 'react-i18next';
import { Badge, Button, Callout, Checkbox, Empty, Input, NewDot, SearchInput, Section, Spinner, StatusPill } from '@/components/ui/primitives';
import { dbExportKey } from './db-export';
import { Modal } from '@/components/ui/Modal';
import { CopyButton } from '@/components/ui/CopyButton';
import { generateSharePassword } from '@shared/share-auth';
import type { DbUserEngine } from '@shared/db-user-rules';
import { envLinesForDatabase, userNameForDatabase } from './db-user-for-database';
import { Dropdown } from '@/components/ui/Dropdown';
import { ActionBar, type ActionBarItem } from '@/components/ui/ActionBar';
import { EntityHeader } from '@/components/ui/EntityHeader';
import { OverflowMenu, type OverflowMenuItem } from '@/components/ui/OverflowMenu';
import { ServiceLogoTile } from '@/components/ServiceLogo';
import { Icon } from '@/components/Icon';
import { DbSnapshotsModal, type DbSnapshotsTarget } from '@/components/DbSnapshotsModal';
import { DbImportModal, type DbImportTarget } from '@/components/DbImportModal';
import { ErdDiagramModal, type ErdTarget } from '@/components/ErdDiagramModal';
import { erdDatabaseNameOk } from '@/lib/erd-share';
import { dbTargetKey, type DbTarget } from '@/lib/databases-cache';
import { dbServerMeta, hasDatabase } from '@/lib/databases-view';
import { useStore } from '@/lib/store';
import { useSeenFeature } from '@/lib/seen-feature';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { formatBytes } from '@/lib/format';
import { useToast } from '@/lib/toast';
import type { DbEngineDetails } from '@shared/ipc';
import { isSystemDatabase } from '@shared/system-databases';
import { DropDatabaseModal } from './DropDatabaseModal';
import { DroppedDatabases } from './DroppedDatabases';
import { BulkDropModal } from './BulkDropModal';
import { canBulkDrop, effectiveSelection, isSelectable, selectAllState, toggleAllVisible, toggleOne } from './bulk-drop';
import { DbUsersSection } from './DbUsersSection';
import { MysqlRootPasswordForm, isMysqlRootAccessDenied } from './MysqlRootPasswordForm';
import { RedisBrowser } from './RedisBrowser';
import { MongoBrowser } from './MongoBrowser';
import { Tabs, tabPanelProps, type TabDef } from '@/components/ui/Tabs';
import {
  adminUiItems,
  notReadyText,
  serverLogoId,
  serverStatus,
  useClientItems,
  useServerActions,
  useServerSetup,
  type DbAdminUi,
  type DbClient,
  type DbServer,
} from './server-actions';
import {
  OPEN_AUTO,
  OPEN_DEFAULT_FEATURE_ID,
  OPEN_DEFAULT_KEY,
  applyOpenDefault,
  openTargetKey,
  orderOpenItems,
  pickableOpenTargets,
} from './open-order';

const ADMIN_NAMES: Record<string, string> = { phpmyadmin: 'phpMyAdmin', adminer: 'Adminer', pgadmin: 'pgAdmin', 'mongo-express': 'mongo-express' };
function openTargetName(item: ActionBarItem): string {
  return item.group === 'clients' ? item.label : (ADMIN_NAMES[openTargetKey(item)] ?? openTargetKey(item));
}

/** The saved default Open target (per machine); `auto` when none is saved. */
function useOpenDefault(): [string, (v: string) => void] {
  const [choice, setChoice] = useState<string>(() => {
    try {
      return localStorage.getItem(OPEN_DEFAULT_KEY) || OPEN_AUTO;
    } catch {
      return OPEN_AUTO;
    }
  });
  const save = useCallback((v: string) => {
    setChoice(v);
    try {
      if (v === OPEN_AUTO) localStorage.removeItem(OPEN_DEFAULT_KEY);
      else localStorage.setItem(OPEN_DEFAULT_KEY, v);
    } catch {
      /* best-effort */
    }
  }, []);
  return [choice, save];
}

/** Show the filter once a list is long enough to need it. */
const FILTER_THRESHOLD = 8;

/** One engine's full page: server details, its databases and its users. */
export function EnginePage({
  server,
  servers,
  onServer,
  loading,
  onDetails,
  reloadEngine,
  dbClients,
  onClientsChanged,
  snapshotsOf,
  onSnapshotsOpened,
}: {
  /** The server shown (the main one, or an extra MySQL/MariaDB version). */
  server: DbServer;
  /** Every server of this engine — more than one offers a Server select (#105). */
  servers: DbServer[];
  onServer: (instance: string | undefined) => void;
  loading: boolean;
  onDetails: (d: DbEngineDetails) => void;
  reloadEngine: (t: DbTarget) => Promise<void>;
  dbClients: DbClient[];
  onClientsChanged: (clients: DbClient[]) => void;
  /** A database whose snapshots the link asks for, also one that was dropped. */
  snapshotsOf: string | null;
  onSnapshotsOpened: () => void;
}) {
  const { t } = useTranslation();
  const { status, config } = useStore();
  const actions = useServerActions(server, { onDetails, reloadEngine });
  const clientItems = useClientItems(server, dbClients, onClientsChanged);
  const [openChoice, setOpenChoice] = useOpenDefault();
  const { seen: defaultSeen, markSeen: markDefaultSeen } = useSeenFeature(OPEN_DEFAULT_FEATURE_ID);
  const setup = useServerSetup(server);
  const state = serverStatus(server, t);
  const meta = dbServerMeta(status, config, server);
  const ready = server.installed && server.running && !server.error;
  // Redis has no databases/users to list: its page is the data browser.
  const isRedis = server.engine === 'redis';
  // MongoDB gets a Browse view beside its overview (databases + users).
  const [mongoView, setMongoView] = useState<'overview' | 'browse'>('overview');
  // Bumped when the create form also made a user, so the Users section loads its list again.
  const [usersVersion, setUsersVersion] = useState(0);
  const onUserCreated = useCallback(() => setUsersVersion((v) => v + 1), []);
  const mongoTabs = server.engine === 'mongodb' && server.installed && server.running;
  const viewTabs: TabDef<'overview' | 'browse'>[] = [
    { id: 'overview', label: t('databases.view.overview') },
    { id: 'browse', label: t('databases.mongo.browse') },
  ];
  const pending = server.installed && server.running && loading && server.databases.length === 0 && !server.error;

  const headerItems: ActionBarItem[] = [];
  if (server.installed && !server.running) {
    headerItems.push({
      id: 'start',
      label: t('common.start'),
      icon: 'play',
      variant: 'primary',
      priority: 30,
      busy: actions.starting,
      onSelect: actions.start,
    });
  }
  // One "Open" button for the first web admin, the other admins and desktop
  // clients in an "Open in ▾" menu once there are two or more of them
  // ("instead of a bunch of buttons, make it a dropdown").
  // phpMyAdmin not installed + an installed desktop client: the client takes the button.
  const openOpts = {
    phpMyAdminMissing: server.adminUis.some((ui) => ui.kind === 'phpmyadmin' && ui.installed === false),
    readyClientIds: dbClients.filter((c) => c.available).map((c) => c.id),
  };
  const automaticItems = orderOpenItems(
    server.installed ? adminUiItems(server, actions.openAdmin, t, undefined, actions.openingAdmin) : [],
    clientItems,
    openOpts,
  );
  // The user's default target takes the button; one that isn't available here falls back to Automatic.
  const pickable = pickableOpenTargets(automaticItems, openOpts);
  const openItems = applyOpenDefault(automaticItems, openChoice, pickable);
  const [firstOpen, ...moreOpen] = openItems;
  // With a real choice (two or more targets) the menu always exists, so the default can be picked there.
  if (moreOpen.length < 2 && pickable.length < 2) {
    headerItems.push(...openItems);
  } else {
    headerItems.push(firstOpen);
    const menuItems: OverflowMenuItem[] = moreOpen.map((item) => ({
      id: item.id,
      // A desktop client's button says only its name; in the menu say what it does.
      label: item.group === 'clients' ? (item.hint ?? item.label) : item.label,
      icon: item.icon,
      disabled: item.busy || item.disabled,
      onSelect: () => item.onSelect?.(),
    }));
    if (pickable.length >= 2) {
      const choose = (v: string) => {
        setOpenChoice(v);
        markDefaultSeen();
      };
      const active = pickable.some((p) => openTargetKey(p) === openChoice) ? openChoice : OPEN_AUTO;
      const entries: [string, string][] = [
        [OPEN_AUTO, t('databases.openDefault.auto')],
        ...pickable.map((p): [string, string] => [openTargetKey(p), t('databases.openDefault.always', { name: openTargetName(p) })]),
      ];
      entries.forEach(([key, label], i) =>
        menuItems.push({
          id: `open-default-${key}`,
          label,
          hint: i === 0 ? t('databases.openDefault.title') : undefined,
          icon: active === key ? 'check' : undefined,
          newDot: i === 0 && !defaultSeen ? t('nav.newFeature') : undefined,
          onSelect: () => choose(key),
        }),
      );
    }
    headerItems.push({
      id: 'open-in',
      label: t('databases.openInMenu'),
      icon: 'external',
      priority: 9,
      group: 'admin',
      render: (mode) => (
        <OverflowMenu
          label={t('databases.openInMenu')}
          triggerText={mode === 'icon' ? '' : t('databases.openInMenu')}
          triggerIcon="external"
          items={menuItems}
        />
      ),
    });
  }
  if (server.installed && server.running && !isRedis) {
    headerItems.push({
      id: 'reload',
      label: t('databases.reload'),
      hint: t('databases.reloadHint'),
      icon: 'refresh',
      group: 'reload',
      busy: actions.reloading,
      onSelect: actions.reload,
    });
  }

  return (
    <div className="flex flex-col gap-4">
      <EntityHeader
        logo={<ServiceLogoTile id={serverLogoId(server)} size={52} title={server.label} />}
        title={server.label}
        status={<StatusPill state={state.state}>{state.label}</StatusPill>}
        fluidActions
        actions={headerItems.length > 0 ? <ActionBar label={server.label} align="end" items={headerItems} /> : undefined}
        meta={[
          ...(meta.version ? [{ key: 'version', label: t('databases.version'), value: meta.version }] : []),
          ...(meta.port ? [{ key: 'port', label: t('databases.port'), value: meta.port }] : []),
          ...(ready && !pending && !isRedis
            ? [
                { key: 'databases', label: t('databases.databases'), value: String(server.databases.length) },
                // MySQL/MariaDB and PostgreSQL list system accounts in `server.users` too: their real
                // count (the users people made) is on the Users card, so the header only counts
                // where every listed user is a user (MongoDB).
                ...(server.engine === 'mongodb'
                  ? [{ key: 'users', label: t('databases.users'), value: String(new Set(server.users.map((u) => u.name)).size) }]
                  : []),
              ]
            : []),
          ...(servers.length > 1
            ? [
                {
                  key: 'server',
                  label: t('databases.server'),
                  value: (
                    <Dropdown
                      controlSize="sm"
                      ariaLabel={t('databases.server')}
                      value={server.instance ?? ''}
                      onChange={(v) => onServer(v || undefined)}
                      className="w-72 max-w-full"
                      options={servers.map((s) => ({ value: s.instance ?? '', label: s.label }))}
                    />
                  ),
                },
              ]
            : []),
        ]}
      />

      {mongoTabs && (
        <Tabs
          tabs={viewTabs}
          active={mongoView}
          onSelect={setMongoView}
          idPrefix="mongo-view"
          aria-label={t('databases.mongo.viewLabel')}
        />
      )}

      <div
        {...(mongoTabs ? { ...tabPanelProps('mongo-view', mongoView), tabIndex: -1 } : {})}
        className="flex flex-col gap-4 focus-visible:outline-none"
      >
        {mongoTabs && mongoView === 'browse' ? (
          <MongoBrowser onStart={actions.start} starting={actions.starting} />
        ) : !server.installed ? (
          <Empty>
            <span className="flex flex-col items-center gap-3">
              {notReadyText(server, t)}
              <Button size="sm" variant={setup.icon === 'play' ? 'primary' : undefined} busy={setup.busy} onClick={setup.run}>
                {!setup.busy && <Icon name={setup.icon} />}
                {setup.label}
              </Button>
            </span>
          </Empty>
        ) : !server.running ? (
          <Empty>
            <span className="flex flex-col items-center gap-3">
              {t('databases.notRunning', { engine: server.label })}
              <Button size="sm" variant="primary" busy={actions.starting} onClick={actions.start}>
                <Icon name="play" />
                {t('common.start')}
              </Button>
            </span>
          </Empty>
        ) : isRedis ? (
          <RedisBrowser onStart={actions.start} starting={actions.starting} />
        ) : server.error ? (
          <div>
            <Callout tone="danger">{server.error}</Callout>
            {server.engine === 'mysql' && !server.instance && isMysqlRootAccessDenied(server.error) && (
              <MysqlRootPasswordForm onSaved={() => reloadEngine(server)} />
            )}
          </div>
        ) : pending ? (
          <SkeletonGroup label={t('common.loading')} className="flex flex-col gap-3">
            <Skeleton className="h-12 rounded-xl" />
            <Skeleton className="h-48 rounded-xl" />
          </SkeletonGroup>
        ) : (
          <>
            {/* One per server: an extra version that stops hands the page to the main server, and a
                "Drop shop?" left open must not mean the main server's shop. */}
            <DatabasesSection
              key={dbTargetKey(server)}
              server={server}
              port={meta.port}
              actions={actions}
              onDetails={onDetails}
              dbClients={dbClients}
              onUserCreated={onUserCreated}
              snapshotsOf={snapshotsOf}
              onSnapshotsOpened={onSnapshotsOpened}
            />
            {server.engine === 'mysql' || server.engine === 'postgres' ? (
              <DbUsersSection key={`${dbTargetKey(server)}-${usersVersion}`} server={server} engine={server.engine} onDetails={onDetails} />
            ) : (
              <Section title={`${t('databases.users')} · ${server.users.length}`}>
                {server.users.length === 0 ? (
                  <p className="text-sm text-text-muted">{t('databases.noUsers')}</p>
                ) : (
                  <ul className="flex flex-wrap gap-1.5">
                    {server.users.map((u, i) => (
                      <li key={`${u.name}-${u.detail ?? ''}-${i}`}>
                        <Badge tone="neutral">
                          {u.kind === 'anonymous' ? (
                            // An account with an empty user name (MariaDB's setup creates
                            // ''@localhost and ''@<hostname>): name it, keep the host.
                            <span dir="ltr">
                              <span className="italic">{t('databases.anonymousUser')}</span>
                              <span className="font-mono text-text-muted" dir="ltr">{u.detail}</span>
                            </span>
                          ) : (
                            <span className="font-mono" dir="ltr">
                              {u.name}
                              {u.detail ? <span className="text-text-muted">{u.detail}</span> : null}
                            </span>
                          )}
                          {u.kind === 'role' && <span className="ms-1 text-text-muted">{t('databases.roleTag')}</span>}
                        </Badge>
                      </li>
                    ))}
                  </ul>
                )}
                {server.users.some((u) => u.kind === 'anonymous') && (
                  <p className="mt-2 text-xs text-text-muted">
                    {t('databases.anonymousUsersHint')}{' '}
                    <code dir="ltr" className="font-mono select-text">DROP USER ''@'localhost';</code>
                  </p>
                )}
              </Section>
            )}
          </>
        )}
      </div>
    </div>
  );
}

function DatabasesSection({
  server,
  port,
  actions,
  onDetails,
  dbClients,
  onUserCreated,
  snapshotsOf,
  onSnapshotsOpened,
}: {
  server: DbServer;
  port?: string;
  actions: ReturnType<typeof useServerActions>;
  onDetails: (d: DbEngineDetails) => void;
  dbClients: DbClient[];
  onUserCreated: () => void;
  snapshotsOf: string | null;
  onSnapshotsOpened: () => void;
}) {
  const { t } = useTranslation();
  const [newName, setNewName] = useState('');
  const [query, setQuery] = useState('');
  const [snapshotTarget, setSnapshotTarget] = useState<DbSnapshotsTarget | null>(null);
  const [dropName, setDropName] = useState<string | null>(null);
  // Bulk drop (new in 1.0.10): tick rows, then one confirmation for all of them.
  const bulkSeen = useSeenFeature('feat-db-bulk-drop');
  const [ticked, setTicked] = useState<ReadonlySet<string>>(() => new Set());
  const [bulkNames, setBulkNames] = useState<string[] | null>(null);
  const closeSnapshots = useCallback(() => setSnapshotTarget(null), []);
  const [importTarget, setImportTarget] = useState<DbImportTarget | null>(null);
  const closeImport = useCallback(() => setImportTarget(null), []);
  // Import .sql (new after 0.33.0-beta.56): one dot on the toolbar button.
  const sqlImportSeen = useSeenFeature('feat-db-import-sql');
  const { markSeen: markSqlImportSeen } = sqlImportSeen;

  // The shell rebuilds `adminUis` on every status tick; keep one stable array per
  // content so the memoized rows below don't re-render every 4 s.
  const uiSignature = JSON.stringify(server.adminUis);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const adminUis = useMemo(() => server.adminUis, [uiSignature]);

  const { engine, instance, label } = server;
  const { openAdmin, create, drop, creating } = actions;
  const openSnapshots = useCallback(
    (database: string) => setSnapshotTarget({ engine, instance, label, database }),
    [engine, instance, label],
  );
  useEffect(() => {
    if (!snapshotsOf) return;
    openSnapshots(snapshotsOf);
    onSnapshotsOpened();
  }, [snapshotsOf, openSnapshots, onSnapshotsOpened]);
  // MySQL/MariaDB + PostgreSQL only: the import streams into their own client.
  const canImport = engine === 'mysql' || engine === 'postgres';
  // Read through a ref so the callback keeps one identity across status ticks
  // (the memoized rows below would otherwise all re-render on every refresh).
  const databasesRef = useRef(server.databases);
  databasesRef.current = server.databases;
  const openImport = useCallback(
    (database?: string) => {
      markSqlImportSeen();
      setImportTarget({ engine, instance, label, database, existing: databasesRef.current });
    },
    [engine, instance, label, markSqlImportSeen],
  );

  // Export .sql (new after 0.33.0-beta.58): a dot on the row menu item.
  const sqlExportSeen = useSeenFeature('feat-db-export-sql');
  const { markSeen: markSqlExportSeen } = sqlExportSeen;
  const { runAction, isBusy } = useAction();
  const toast = useToast();
  const exportSql = useCallback(
    (database: string) => {
      markSqlExportSeen();
      void runAction({
        key: dbExportKey(engine, instance, database),
        label: t('databases.sqlExport.rowAction'),
        startToast: false,
        successToast: false,
        run: async () => {
          const res = await envkit.dbExport.run(engine, database, instance);
          if (res.canceled) return;
          toast.success(
            t('databases.sqlExport.done', { name: database, size: formatBytes(res.size), path: res.path }),
          );
        },
      });
    },
    [engine, instance, markSqlExportSeen, runAction, t, toast],
  );

  // ER diagram (new after 0.34.0-beta.8; the Rust app only, where envkit.dbSchema exists): the
  // database's structure drawn in-app.
  const canErd = canImport && envkit.dbSchema !== undefined;
  const erdSeen = useSeenFeature('feat-db-erd');
  const { markSeen: markErdSeen } = erdSeen;
  const [erdTarget, setErdTarget] = useState<ErdTarget | null>(null);
  const closeErd = useCallback(() => setErdTarget(null), []);
  const openErd = useCallback(
    (database: string) => {
      markErdSeen();
      setErdTarget({ engine, instance, database });
    },
    [engine, instance, markErdSeen],
  );

  // Desktop clients that open one database (TablePlus, #173; new after 0.33.0-beta.59).
  // They connect to the server shown. One array per content keeps the memoized rows from
  // re-rendering on every refresh.
  const clientSignature = JSON.stringify(
    dbClients.filter((c) => c.available && c.opensDatabase && c.engines.includes(engine)).map((c) => ({ id: c.id, name: c.name })),
  );
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const rowClients = useMemo(() => JSON.parse(clientSignature) as RowClient[], [clientSignature]);
  const openInClientSeen = useSeenFeature('feat-db-open-in-client');
  const { markSeen: markOpenInClientSeen } = openInClientSeen;
  const openInClient = useCallback(
    (client: RowClient, database: string) => {
      markOpenInClientSeen();
      void runAction({
        key: `db-client-${engine}@${instance ?? 'main'}-${client.id}-${database}`,
        label: client.name,
        run: () => envkit.databases.openClient(engine, client.id, database, instance),
      });
    },
    [engine, instance, markOpenInClientSeen, runAction],
  );

  // "Also create a user with a random password" (new after
  // 0.34.0-beta.15): MySQL/MariaDB and PostgreSQL, the engines with users. The choice is kept
  // per browser profile; the dot goes on the first look.
  const userEngine = engine === 'mysql' || engine === 'postgres' ? engine : null;
  const withUserSeen = useSeenFeature('feat-db-create-with-user');
  const [withUser, setWithUser] = useState(() => {
    try {
      return localStorage.getItem(WITH_USER_KEY) === '1';
    } catch {
      return false;
    }
  });
  const [credentials, setCredentials] = useState<NewDbCredentials | null>(null);

  const submit = async () => {
    const name = newName.trim();
    if (!name) return;
    if (!(await create(name))) return;
    setNewName('');
    if (!userEngine || !withUser) return;
    const user = userNameForDatabase(userEngine, name);
    // Same generator as Users → Generate: crypto-random, no look-alike characters.
    const password = generateSharePassword(DB_USER_GENERATED_LENGTH);
    await runAction({
      key: `db-create-user-${engine}@${instance ?? 'main'}-${user}`,
      label: t('databases.createWithUser.creatingUser', { name: user }),
      successToast: false,
      run: async () => {
        await envkit.databases.createUser(
          userEngine,
          { name: user, password, grants: [{ database: name, access: 'full' }] },
          instance,
        );
        onUserCreated();
        setCredentials({ engine: userEngine, port, database: name, user, password });
      },
    });
  };

  const needle = query.trim().toLowerCase();
  const visible = needle ? server.databases.filter((db) => db.toLowerCase().includes(needle)) : server.databases;
  const bulkOk = canBulkDrop(engine);
  const selection = effectiveSelection(engine, server.databases, ticked);
  const allState = selectAllState(engine, visible, ticked);
  const hasSelectable = visible.some((db) => isSelectable(engine, db));
  const toggleRow = useCallback((db: string) => setTicked((cur) => toggleOne(engine, db, cur)), [engine]);

  return (
    <Section title={`${t('databases.databases')} · ${server.databases.length}`}>
      <div className="flex flex-col gap-3">
        <div className="flex flex-wrap items-center gap-2">
          <form
            className="flex min-w-64 flex-[2] items-center gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              void submit();
            }}
          >
            <Input
              controlSize="sm"
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              placeholder={t('databases.createPlaceholder')}
              aria-label={t('databases.createPlaceholder')}
              className="min-w-0 flex-1"
            />
            <Button size="sm" variant="primary" type="submit" busy={creating} disabled={!newName.trim()}>
              {t('databases.create')}
            </Button>
            {canImport && (
              <Button size="sm" type="button" onClick={() => openImport()}>
                <Icon name="upload" size={13} />
                {t('databases.sqlImport.open')}
                {!sqlImportSeen.seen && <NewDot title={t('nav.newFeature')} />}
              </Button>
            )}
          </form>
          {userEngine && (
            <label className="flex basis-full items-center gap-2 text-sm text-text-muted">
              <Checkbox
                checked={withUser}
                onChange={(e) => {
                  const on = e.target.checked;
                  setWithUser(on);
                  withUserSeen.markSeen();
                  try {
                    localStorage.setItem(WITH_USER_KEY, on ? '1' : '0');
                  } catch {
                    // Private window or blocked storage: the choice lasts this page only.
                  }
                }}
              />
              {t('databases.createWithUser.option')}
              {!withUserSeen.seen && <NewDot title={t('nav.newFeature')} />}
            </label>
          )}
          {server.databases.length > FILTER_THRESHOLD && (
            <SearchInput
              wrapperClassName="min-w-48 flex-1"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t('databases.filterPlaceholder')}
              aria-label={t('databases.filterPlaceholder')}
            />
          )}
        </div>

        {server.databases.length === 0 ? (
          <p className="text-sm text-text-muted">{t('databases.noDatabases')}</p>
        ) : visible.length === 0 ? (
          <p className="text-sm text-text-muted">{t('databases.noMatches', { query: query.trim() })}</p>
        ) : (
          <>
          {bulkOk && hasSelectable && (
            <div className="flex min-h-9 items-center gap-3 border-t border-border py-1.5">
              <Checkbox
                checked={allState === 'all'}
                ref={(el) => {
                  if (el) el.indeterminate = allState === 'some';
                }}
                onChange={() => {
                  bulkSeen.markSeen();
                  setTicked((cur) => toggleAllVisible(engine, visible, cur));
                }}
                aria-label={t('databases.bulkDrop.selectAll')}
              />
              <span className="text-sm text-text-muted">
                {selection.length > 0 ? t('databases.bulkDrop.sel', { count: selection.length }) : t('databases.bulkDrop.select')}
              </span>
              {!bulkSeen.seen && <NewDot title={t('nav.newFeature')} />}
              {selection.length > 0 && (
                <div className="ms-auto flex items-center gap-2">
                  <Button size="sm" variant="ghost" onClick={() => setTicked(new Set())}>
                    {t('databases.bulkDrop.clear')}
                  </Button>
                  <Button size="sm" variant="danger" onClick={() => setBulkNames(selection)}>
                    {t('databases.bulkDrop.dropSel', { count: selection.length })}
                  </Button>
                </div>
              )}
            </div>
          )}
          <ul className="flex flex-col divide-y divide-border border-y border-border">
            {visible.map((db) => (
              <DatabaseRow
                key={db}
                name={db}
                system={engine !== 'redis' && isSystemDatabase(engine, db)}
                // The engine's own databases can't be dropped, so neither Drop nor a
                // snapshot restore (which drops first) could ever succeed. Mongo has
                // no snapshots.
                canSnapshot={engine !== 'mongodb'}
                engineLabel={label}
                adminUis={adminUis}
                onOpen={openAdmin}
                onSnapshots={openSnapshots}
                onImport={canImport ? openImport : undefined}
                onExport={canImport ? exportSql : undefined}
                exportNew={!sqlExportSeen.seen}
                // A running export shows on its own row (one per database, so several at once
                // stay visible), from the save dialog until the dump is written.
                exporting={canImport && isBusy(dbExportKey(engine, instance, db))}
                onErd={canErd ? openErd : undefined}
                erdNew={!erdSeen.seen}
                clients={rowClients}
                onOpenClient={openInClient}
                clientNew={!openInClientSeen.seen}
                onDrop={setDropName}
                selectable={isSelectable(engine, db)}
                checked={ticked.has(db)}
                onToggle={toggleRow}
              />
            ))}
          </ul>
          </>
        )}
        {/* Read again once the dialog closes: a snapshot may be gone by then. */}
        <DroppedDatabases server={server} onOpen={openSnapshots} paused={snapshotTarget !== null} />
      </div>
      <DbSnapshotsModal
        target={snapshotTarget}
        gone={snapshotTarget !== null && !hasDatabase(engine, server.databases, snapshotTarget.database)}
        onClose={closeSnapshots}
        onDetails={onDetails}
      />
      <DbImportModal target={importTarget} onClose={closeImport} onDetails={onDetails} />
      <ErdDiagramModal target={erdTarget} onClose={closeErd} />
      <DropDatabaseModal
        name={dropName}
        engine={engine}
        engineLabel={label}
        onCancel={() => setDropName(null)}
        onConfirm={async (name, snapshotFirst) => {
          await drop(name, snapshotFirst);
          setDropName(null);
        }}
      />
      <BulkDropModal
        names={bulkNames}
        engine={engine}
        engineLabel={label}
        onClose={() => setBulkNames(null)}
        dropOne={async (name, snapshotFirst) => {
          const { snapshotId, ...details } = await envkit.databases.drop(engine, name, instance, snapshotFirst);
          onDetails(details);
          return snapshotId;
        }}
        onFinished={(results) => {
          const gone = new Set(results.filter((r) => r.ok).map((r) => r.name));
          setTicked((cur) => new Set([...cur].filter((n) => !gone.has(n))));
        }}
      />
      <NewCredentialsModal credentials={credentials} onClose={() => setCredentials(null)} />
    </Section>
  );
}

/** localStorage: "Also create a user with a random password" stays ticked once ticked. */
const WITH_USER_KEY = 'envkit.databases.createWithUser';
/** Same length as Users → Generate: 20 characters of a 57-symbol alphabet (~116 bits). */
const DB_USER_GENERATED_LENGTH = 20;

interface NewDbCredentials {
  engine: DbUserEngine;
  port?: string;
  database: string;
  user: string;
  password: string;
}

/** The new database's user and password, shown once, with a ready `.env` block. */
function NewCredentialsModal({ credentials, onClose }: { credentials: NewDbCredentials | null; onClose: () => void }) {
  const { t } = useTranslation();
  // Keep the last credentials so the closing animation still has content to show.
  const last = useRef<NewDbCredentials | null>(null);
  if (credentials) last.current = credentials;
  const c = credentials ?? last.current;
  const env = c ? envLinesForDatabase(c.engine, c.port, c.database, c.user, c.password) : '';
  const row = (label: string, value: string, copyLabel: string) => (
    <div className="flex items-center gap-2">
      <span className="w-24 shrink-0 text-sm text-text-muted">{label}</span>
      <code dir="ltr" className="min-w-0 flex-1 truncate rounded-md bg-surface-raised px-2 py-1 font-mono text-sm select-text">
        {value}
      </code>
      <CopyButton value={value} label={copyLabel} toast={t('databases.createWithUser.copied')} />
    </div>
  );
  return (
    <Modal open={credentials !== null} onClose={onClose} title={t('databases.createWithUser.title')} className="max-w-lg" guardChanges={false}>
      {c && (
        <div className="flex flex-col gap-4">
          <p className="text-sm text-text-muted">{t('databases.createWithUser.intro', { database: c.database })}</p>
          <div className="flex flex-col gap-2">
            {row(t('databases.createWithUser.database'), c.database, t('databases.createWithUser.copyDatabase'))}
            {row(t('databases.createWithUser.user'), c.user, t('databases.createWithUser.copyUser'))}
            {row(t('databases.createWithUser.password'), c.password, t('databases.createWithUser.copyPassword'))}
          </div>
          <div className="flex flex-col gap-1.5">
            <div className="flex items-center justify-between gap-2">
              <span className="text-sm font-medium">{t('databases.createWithUser.envTitle')}</span>
              <CopyButton value={env} label={t('databases.createWithUser.copyEnv')} toast={t('databases.createWithUser.copied')}>
                {t('databases.createWithUser.copyEnv')}
              </CopyButton>
            </div>
            <pre dir="ltr" className="overflow-x-auto rounded-lg bg-surface-raised px-3 py-2 font-mono text-xs select-text">
              {env}
            </pre>
          </div>
          <Callout tone="info">{t('databases.createWithUser.once')}</Callout>
          <div className="flex justify-end">
            <Button variant="primary" onClick={onClose}>
              {t('databases.createWithUser.done')}
            </Button>
          </div>
        </div>
      )}
    </Modal>
  );
}

/** A desktop client offered on each database row. */
type RowClient = { id: DbClient['id']; name: string };

/**
 * One database. Primitive props + stable callbacks, so the status poll doesn't
 * re-render (and re-measure) every row. Actions are always visible — no
 * hover-only reveal — and fit one line: Snapshots, Open (same column on every
 * row, system databases included), then a "⋯" menu.
 */
const DatabaseRow = memo(function DatabaseRow({
  name,
  system,
  canSnapshot,
  engineLabel,
  adminUis,
  onOpen,
  onSnapshots,
  onImport,
  onExport,
  exportNew,
  exporting,
  onErd,
  erdNew,
  clients,
  onOpenClient,
  clientNew,
  onDrop,
  selectable,
  checked,
  onToggle,
}: {
  name: string;
  system: boolean;
  canSnapshot: boolean;
  engineLabel: string;
  adminUis: DbAdminUi[];
  onOpen: (ui: DbAdminUi, db?: string) => void;
  onSnapshots: (db: string) => void;
  /** Import a .sql file into this database (MySQL/MariaDB + PostgreSQL). */
  onImport?: (db: string) => void;
  /** Export this database to a .sql file (MySQL/MariaDB + PostgreSQL). */
  onExport?: (db: string) => void;
  exportNew: boolean;
  /** An export of this database is running: an "Exporting…" pill, and no second export. */
  exporting: boolean;
  /** Draw this database's structure as an ER diagram (MySQL/MariaDB + PostgreSQL, Rust app). */
  onErd?: (db: string) => void;
  erdNew: boolean;
  /** Desktop clients that open this database directly (TablePlus). */
  clients: RowClient[];
  onOpenClient: (client: RowClient, db: string) => void;
  clientNew: boolean;
  onDrop: (db: string) => void;
  /** Shows the bulk-drop checkbox (never for system databases). */
  selectable: boolean;
  checked: boolean;
  onToggle: (db: string) => void;
}) {
  const { t } = useTranslation();
  const [primary, ...others] = adminUis;
  const menu: OverflowMenuItem[] = others.map((ui) => ({
    id: `open-${ui.kind}`,
    label: t('databases.openDbIn', { ui: ui.label }),
    icon: 'external',
    onSelect: () => onOpen(ui, name),
  }));
  for (const c of clients) {
    menu.push({
      id: `open-client-${c.id}`,
      label: t('databases.openDbIn', { ui: c.name }),
      icon: 'external',
      newDot: clientNew ? t('nav.newFeature') : undefined,
      onSelect: () => onOpenClient(c, name),
    });
  }
  if (!system && onImport) {
    menu.push({ id: 'import', label: t('databases.sqlImport.rowAction'), icon: 'upload', onSelect: () => onImport(name) });
  }
  if (!system && onExport) {
    menu.push({
      id: 'export',
      label: t('databases.sqlExport.rowAction'),
      icon: 'download',
      newDot: exportNew ? t('nav.newFeature') : undefined,
      disabled: exporting,
      onSelect: () => onExport(name),
    });
  }
  // A name the daemon's dump refuses (validate_name) gets no ER diagram.
  if (!system && onErd && erdDatabaseNameOk(name)) {
    menu.push({
      id: 'erd',
      label: t('databases.erd.rowAction'),
      icon: 'layers',
      newDot: erdNew ? t('nav.newFeature') : undefined,
      onSelect: () => onErd(name),
    });
  }
  if (!system) {
    menu.push({ id: 'drop', label: t('databases.drop'), danger: true, onSelect: () => onDrop(name) });
  }

  return (
    <li className="flex min-h-11 items-center gap-3 py-1.5">
      <span className="flex w-4 shrink-0 items-center">
        {selectable && (
          <Checkbox checked={checked} onChange={() => onToggle(name)} aria-label={t('databases.bulkDrop.selectRow', { name })} />
        )}
      </span>
      <div className="flex min-w-0 flex-1 items-center gap-2">
        <span className="truncate font-mono text-sm text-foreground" dir="ltr" title={name}>
          {name}
        </span>
        {system && (
          <span
            className="shrink-0 rounded-full border border-border px-2 py-0.5 text-xs text-text-muted"
            title={t('databases.systemHint', { engine: engineLabel })}
          >
            {t('databases.system')}
          </span>
        )}
        {exporting && (
          <span className="inline-flex shrink-0 items-center gap-1.5 rounded-full border border-border px-2 py-0.5 text-xs text-text-muted">
            <Spinner className="size-3" />
            {t('databases.sqlExport.exporting')}
          </span>
        )}
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        {canSnapshot && !system && (
          <Button size="sm" variant="ghost" onClick={() => onSnapshots(name)}>
            <Icon name="clock" />
            {t('databases.snapshots.open')}
          </Button>
        )}
        {primary && (
          <Button
            size="sm"
            variant="ghost"
            onClick={() => onOpen(primary, name)}
            title={t('databases.openDbHint', { ui: primary.label })}
          >
            <Icon name="external" />
            {t('databases.openDb')}
          </Button>
        )}
        {menu.length > 0 ? (
          <OverflowMenu items={menu} label={t('databases.moreRowActions', { name })} size="sm" />
        ) : (
          // Keeps the action column aligned when a row has nothing to tuck away.
          <span className="w-8" aria-hidden="true" />
        )}
      </div>
    </li>
  );
});
