import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate, useParams, useSearchParams } from 'react-router-dom';
import { Tabs, tabPanelProps, type TabDef } from '@/components/ui/Tabs';
import { buildDatabasesShell } from '@/lib/databases-shell';
import { dbTargetKey, getDbEngineDetailsCached } from '@/lib/databases-cache';
import {
  DB_SERVER_STORAGE_KEY,
  DB_VIEW_STORAGE_KEY,
  DB_VIEWS,
  dbViewPath,
  pickServer,
  resolveDbView,
  type DbView,
} from '@/lib/databases-view';
import { envkit } from '@/lib/envkit';
import { useStore } from '@/lib/store';
import { useFocusRefresh } from '@/lib/use-focus-refresh';
import { DatabasesOverview } from './databases/Overview';
import { EnginePage } from './databases/EnginePage';
import { useIdleVersions } from '@/lib/idle-versions';
import { serverStatus, type DbClient, type DbServer } from './databases/server-actions';
import { useDbDetails } from './databases/use-db-details';
import { StatusDot } from '@/components/ui/primitives';

const TAB_PREFIX = 'databases';

function readStorage(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeStorage(key: string, value: string | null): void {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    // Storage unavailable — the selection just isn't remembered.
  }
}

/**
 * Databases: an Overview of every server, then one full page per engine.
 * The view is a route (`/databases/:view?`, `?server=` for an extra MySQL/MariaDB
 * version, `?snapshots=` for a database's snapshots) so it deep-links, and the last one is
 * remembered.
 */
export function Databases() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const { view: viewParam } = useParams();
  const [searchParams] = useSearchParams();
  const { status, config } = useStore();
  const shell = useMemo(() => buildDatabasesShell(status, config), [status, config]);
  const { details, loading, onDetails, reloadEngine } = useDbDetails(status);
  const [dbClients, setDbClients] = useState<DbClient[]>([]);

  // Resolved during render (no redirect flash): the URL, else the remembered view.
  const view = resolveDbView(viewParam, readStorage(DB_VIEW_STORAGE_KEY));
  const requestedServer = searchParams.get('server') ?? (viewParam ? null : readStorage(DB_SERVER_STORAGE_KEY));

  // Detect desktop DB clients (HeidiSQL / TablePlus) for the "Open in…" /
  // "Install…" buttons. Keep the full list so installable-but-missing ones can offer
  // an install. Re-detected when the window regains focus: a client installed or
  // removed outside EnvKit (deleting tools\heidisql by hand) otherwise kept its
  // stale button until the page was re-opened. Throttled (useFocusRefresh): each
  // detection runs where.exe/reg.exe, and a console window from one of them took the
  // focus and handed it back, so the focus handler re-ran it in a loop on Windows 11.
  const aliveRef = useRef(true);
  const detectClients = useCallback(
    () =>
      envkit.databases
        .listClients()
        .then((cs) => {
          if (aliveRef.current) setDbClients(cs);
        })
        .catch(() => {}),
    [],
  );
  useEffect(() => {
    aliveRef.current = true;
    void detectClients();
    return () => {
      aliveRef.current = false;
    };
  }, [detectClients]);
  useFocusRefresh(detectClients);

  const idleVersions = useIdleVersions(status?.bundledServices);
  const servers: DbServer[] = useMemo(
    () =>
      shell.engines.map((engine) => {
        const idle = engine.installed ? undefined : idleVersions[engine.engine];
        if (idle) return { ...engine, idle };
        const live = details[dbTargetKey(engine)] ?? getDbEngineDetailsCached(engine);
        if (!live) return engine;
        return { ...engine, databases: live.databases, users: live.users, error: live.error };
      }),
    [shell, details, idleVersions],
  );

  const engineServers = view === 'overview' ? [] : servers.filter((s) => s.engine === view);
  const server = pickServer(engineServers, requestedServer);

  // Keep the URL in step with what is shown (bare /databases → the remembered
  // view) and remember the choice for next time.
  const currentPath = dbViewPath(view, server?.instance);
  const urlPath = viewParam
    ? dbViewPath(viewParam as DbView, searchParams.get('server') ?? undefined)
    : '/databases';
  useEffect(() => {
    writeStorage(DB_VIEW_STORAGE_KEY, view);
    if (view === 'mysql') writeStorage(DB_SERVER_STORAGE_KEY, server?.instance ?? null);
    if (urlPath !== currentPath) navigate(currentPath, { replace: true });
  }, [view, server?.instance, urlPath, currentPath, navigate]);

  // `?snapshots=<database>` opens them once.
  const onSnapshotsOpened = useCallback(() => navigate(currentPath, { replace: true }), [navigate, currentPath]);

  const select = useCallback(
    (next: DbView) => {
      // Saved before navigating: bare /databases (the Overview's route) resolves
      // to the remembered view, so it must already say 'overview'.
      writeStorage(DB_VIEW_STORAGE_KEY, next);
      const instance = next === 'mysql' ? readStorage(DB_SERVER_STORAGE_KEY) ?? undefined : undefined;
      navigate(dbViewPath(next, instance));
    },
    [navigate],
  );

  const tabs: TabDef<DbView>[] = DB_VIEWS.map((id) => {
    if (id === 'overview') return { id, label: t('databases.view.overview') };
    // The main server names the tab; its state rides along as a dot + hidden word
    // (never colour alone — the word is read out with the tab name).
    const main = servers.find((s) => s.engine === id && !s.instance);
    const state = main ? serverStatus(main, t) : null;
    const name = id === 'mysql' ? 'MySQL / MariaDB' : (main?.label ?? id);
    return {
      id,
      label: (
        <>
          <StatusDot size="xs" state={main?.running ? 'running' : main?.installed ? 'stopped' : 'notSetUp'} />
          {name}
          {state && <span className="sr-only">, {state.label}</span>}
        </>
      ),
    };
  });

  return (
    <div className="flex flex-col gap-4">
      <p className="max-w-3xl text-sm text-text-secondary">{t('databases.intro')}</p>
      <Tabs
        tabs={tabs}
        active={view}
        onSelect={select}
        idPrefix={TAB_PREFIX}
        aria-label={t('databases.view.label')}
      />
      <div {...tabPanelProps(TAB_PREFIX, view)} tabIndex={-1} className="focus-visible:outline-none">
        {view === 'overview' || !server ? (
          <DatabasesOverview
            servers={servers}
            loading={loading}
            onDetails={onDetails}
            reloadEngine={reloadEngine}
          />
        ) : (
          <EnginePage
            server={server}
            servers={engineServers}
            onServer={(instance) => navigate(dbViewPath(view, instance), { replace: true })}
            snapshotsOf={searchParams.get('snapshots')}
            onSnapshotsOpened={onSnapshotsOpened}
            loading={loading.has(dbTargetKey(server))}
            onDetails={onDetails}
            reloadEngine={reloadEngine}
            dbClients={dbClients}
            onClientsChanged={setDbClients}
          />
        )}
      </div>
    </div>
  );
}
