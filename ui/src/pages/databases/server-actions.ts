import { useCallback, useLayoutEffect, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate } from 'react-router-dom';
import type { TFunction } from 'i18next';
import type { StatusState } from '@/components/ui/primitives';
import type { ActionBarItem } from '@/components/ui/ActionBar';
import { useAction } from '@/lib/action';
import { adminUiNotServed } from '@/lib/admin-ui-served';
import { dbTargetKey, type DbTarget } from '@/lib/databases-cache';
import { needsAdminUiEnable } from '@/lib/databases-shell';
import { envkit } from '@/lib/envkit';
import { activateIdle, versionNames } from '@/lib/idle-versions';
import { mysqlLogoId, mysqlLogoIdFromServer } from '@/lib/mysql-engine';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import type { DbEngineDetails, DatabasesOverview } from '@shared/ipc';
import type { AppConfig } from '@/lib/types';
import { adminerDatabaseUrl } from '../../../../shared/adminer-links';
import { httpsUrl } from '@shared/site-url';
import { dbViewPath } from '@/lib/databases-view';
import { configHttpsPort } from '@/lib/site-url';

/** `idle`: versions installed while none is active (lib/idle-versions.ts), newest first. */
export type DbServer = DatabasesOverview['engines'][number] & { idle?: readonly string[] };
export type DbAdminUi = DbServer['adminUis'][number];
export type DbClient = Awaited<ReturnType<typeof envkit.databases.listClients>>[number];

export function serverStatus(server: DbServer, t: TFunction): { label: string; state: StatusState } {
  if (!server.installed) return { label: server.idle?.length ? t('serviceDetail.noVersionActive') : t('common.notInstalled'), state: 'notSetUp' };
  if (!server.running) return { label: t('services.status.stopped'), state: 'stopped' };
  return { label: t('services.status.running'), state: 'running' };
}

/** The sentence under a server that isn't installed, or has no active version. */
export function notReadyText(server: DbServer, t: TFunction): string {
  if (!server.idle?.length) return t('databases.notInstalled', { engine: server.label });
  return `${t('serviceDetail.noVersionActiveNote', { versions: versionNames(server.engine, server.label, server.idle) })} ${t('serviceDetail.ownDataNote')}`;
}

/** The way on from there: install, switch to the one version there is, or choose between several. */
export function useServerSetup(server: DbServer): { label: string; icon: 'download' | 'play' | 'chevronRight'; busy: boolean; run: () => void } {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const { refresh } = useStore();
  const { runAction, isBusy } = useAction();
  const open = () => void navigate(`/services/${server.engine}`);
  const [only, more] = server.idle ?? [];
  if (!only) return { label: t('databases.installFromServices'), icon: 'download', busy: false, run: open };
  if (more) return { label: t('serviceDetail.chooseVersion'), icon: 'chevronRight', busy: false, run: open };
  const label = t('serviceDetail.switchToVersion', { version: versionNames(server.engine, server.label, [only]) });
  const key = `db-activate-${server.engine}`;
  return {
    label,
    icon: 'play',
    busy: isBusy(key),
    run: () => void runAction({ key, label, run: () => activateIdle(server.engine, only).finally(refresh) }),
  };
}

export function serverLogoId(server: DbServer): string {
  if (server.engine === 'mysql' && server.idle?.[0]) return mysqlLogoId(server.idle[0]);
  if (server.engine === 'postgres') return 'postgres';
  if (server.engine !== 'mysql') return server.engine;
  // Extra servers carry `instance`. The main card's label is "MySQL 8.4 · :3306"
  // or "MariaDB 11.4 · :3306" once more than one is running; "MySQL / MariaDB"
  // (no version) stays the MariaDB mark, which is what that service id installs.
  return mysqlLogoIdFromServer(server.instance, server.label);
}

// Deep-link straight to a database (envkit-releases #23). phpMyAdmin + mongo-express
// support it via URL; pgAdmin is a SPA with no stable per-db link, so it opens the
// admin root.
function dbAdminPath(ui: DbAdminUi, db?: string): string {
  if (db === undefined) return '';
  if (ui.kind === 'phpmyadmin') return `/index.php?route=/database/structure&db=${encodeURIComponent(db)}`;
  if (ui.kind === 'mongo-express') return `/db/${encodeURIComponent(db)}/`;
  return '';
}

function adminActionKey(server: DbServer, ui: DbAdminUi, db?: string): string {
  return `db-admin-${dbTargetKey(server)}-${ui.kind}-${db ?? 'root'}`;
}

/**
 * Every action one database server offers, shared by the Overview row and the
 * engine page. Callbacks are stable (the latest server is read from a ref), so
 * memoized database rows don't re-render on the 4 s status tick.
 */
export function useServerActions(
  server: DbServer,
  { onDetails, reloadEngine }: { onDetails: (d: DbEngineDetails) => void; reloadEngine: (t: DbTarget) => Promise<void> },
) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { config, refreshLive, setConfig } = useStore();
  const toast = useToast();
  const ref = useRef(server);
  useLayoutEffect(() => {
    ref.current = server;
  });
  // `mysql`, or `mysql@<version>` for an extra MySQL/MariaDB server (#105).
  const targetKey = dbTargetKey(server);

  const start = useCallback(() => {
    const s = ref.current;
    void runAction({
      key: `svc-${s.engine}-start`,
      label: `${t('common.start')} ${s.label}`,
      run: async () => {
        await envkit.service.start(s.engine);
        await refreshLive();
      },
    });
  }, [runAction, refreshLive, t]);

  // Open an admin UI, optionally deep-linked to a specific database.
  const openAdmin = useCallback(
    (ui: DbAdminUi, db?: string) => {
      const s = ref.current;
      void runAction({
        key: adminActionKey(s, ui, db),
        // Names the action in an error toast; the start notice is our own below.
        label: t('databases.openAdmin', { ui: ui.label }),
        startToast: false,
        successToast: false,
        run: async () => {
          if (adminUiNotServed(ui.kind, config?.general?.web_server)) {
            toast.warning(t('adminUi.notOnApache', { ui: ui.label }));
            return;
          }
          if (ui.kind === 'pgadmin' || ui.kind === 'mongo-express') {
            // Ask the engine, not `ui.enabled`: that flag comes from the store's
            // config, which a toggle on the Services page didn't refresh — so with
            // pgAdmin turned off there, this opened a dead URL and nothing else
            // happened.
            const live = await envkit.adminUi.status();
            const cur = ui.kind === 'pgadmin' ? live.pgadmin : live.mongoExpress;
            if (needsAdminUiEnable(cur)) {
              const turningOn = toast.pending(t('databases.enablingAdmin', { ui: ui.label }));
              try {
                if (ui.kind === 'pgadmin') await envkit.adminUi.setPgAdmin(true);
                else await envkit.adminUi.setMongoExpress(true);
              } finally {
                turningOn.dismiss();
              }
              setConfig((await envkit.config()) as AppConfig);
            }
          } else if (ui.kind === 'phpmyadmin') {
            // Installs phpMyAdmin when it isn't on disk, then enables the vhost (#115). Also
            // when it is on already: that starts a stopped PHP, web server and MySQL and adds
            // the hosts entry, and warns when PHP or the web server isn't installed. Opening
            // it with PHP stopped was a 502 and nothing else.
            await envkit.adminUi.setPhpMyAdmin(true);
          }
          const url = ui.kind === 'adminer'
            ? (db === undefined ? ui.url : adminerDatabaseUrl(ui.url, db))
            : `${httpsUrl(ui.hostname, configHttpsPort(config))}${dbAdminPath(ui, db)}`;
          await envkit.shell.openExternal(url);
          await reloadEngine(s);
        },
      });
    },
    [config, runAction, reloadEngine, setConfig, t, toast],
  );

  /** Resolves true once the database exists (so the caller can clear its field). */
  const create = useCallback(
    async (name: string): Promise<boolean> => {
      const s = ref.current;
      let ok = false;
      await runAction({
        key: `db-create-${dbTargetKey(s)}`,
        label: t('databases.creating'),
        successMessage: t('databases.created', { name }),
        run: async () => {
          const details = await envkit.databases.create(s.engine, name, s.instance);
          onDetails(details);
          ok = true;
        },
      });
      return ok;
    },
    [runAction, onDetails, t],
  );

  const drop = useCallback(
    (name: string, snapshotFirst: boolean) => {
      const s = ref.current;
      return runAction({
        key: `db-drop-${dbTargetKey(s)}-${name}`,
        label: `${t('databases.drop')} ${name}`,
        successToast: false,
        run: async () => {
          const { snapshotId, ...details } = await envkit.databases.drop(s.engine, name, s.instance, snapshotFirst);
          onDetails(details);
          if (!snapshotId) return toast.success(t('databases.dropped', { name }));
          const path = dbViewPath(s.engine, s.instance, name);
          toast.success(t('databases.dropSnapshot.kept', { name }), {
            action: { label: t('databases.snapshots.open'), onClick: () => (window.location.hash = `#${path}`) },
          });
        },
      });
    },
    [runAction, onDetails, t, toast],
  );

  const reload = useCallback(() => {
    void runAction({
      key: `db-reload-${dbTargetKey(ref.current)}`,
      successToast: false,
      run: () => reloadEngine(ref.current),
    });
  }, [runAction, reloadEngine]);

  return {
    start,
    starting: isBusy(`svc-${server.engine}-start`),
    creating: isBusy(`db-create-${targetKey}`),
    reloading: isBusy(`db-reload-${targetKey}`),
    openAdmin,
    /** True while "Open <ui>" is enabling/opening it. */
    openingAdmin: (ui: DbAdminUi) => isBusy(adminActionKey(server, ui)),
    create,
    drop,
    reload,
  };
}

/** "Open phpMyAdmin" / "Install phpMyAdmin and open" etc. for one server. */
export function adminUiItems(
  server: DbServer,
  openAdmin: (ui: DbAdminUi) => void,
  t: TFunction,
  priority = 10,
  busy?: (ui: DbAdminUi) => boolean,
): ActionBarItem[] {
  return server.adminUis.map((ui) => {
    const needsInstall = ui.kind === 'phpmyadmin' && ui.installed === false;
    const off = (ui.kind === 'pgadmin' || ui.kind === 'mongo-express') && !ui.enabled;
    return {
      id: `admin-${ui.kind}`,
      label: needsInstall
        ? t('databases.installAdmin', { ui: ui.label })
        : t('databases.openAdmin', { ui: ui.label }),
      hint: needsInstall
        ? t('databases.installAdminHint', { ui: ui.label })
        : off
          ? t('databases.openAdminEnableHint', { ui: ui.label })
          : t('databases.openAdminHint'),
      icon: needsInstall ? 'download' : 'external',
      busy: busy?.(ui) ?? false,
      priority,
      group: 'admin',
      onSelect: () => openAdmin(ui),
    };
  });
}

/**
 * Desktop clients (HeidiSQL / TablePlus) for a running server: available ones
 * open, installable ones install. They connect to the server shown, an extra
 * MySQL/MariaDB version (#105) on its own port.
 */
export function useClientItems(
  server: DbServer,
  dbClients: DbClient[],
  onClientsChanged: (clients: DbClient[]) => void,
): ActionBarItem[] {
  const { t } = useTranslation();
  const { runAction } = useAction();
  if (!server.installed || !server.running) return [];
  const items: ActionBarItem[] = [];
  for (const c of dbClients.filter((client) => client.engines.includes(server.engine))) {
    // TablePlus "install" opens its download page, and the app knows a macOS and a Windows page only
    // (src/main/engine-bridge.ts): on Linux the button could only open the Windows one.
    if (c.id === 'tableplus' && !c.available && envkit.platform === 'linux') continue;
    if (c.available) {
      items.push({
        id: `client-${c.id}`,
        label: c.name,
        hint: t('databases.openInClient', { client: c.name }),
        icon: 'external',
        variant: 'ghost',
        group: 'clients',
        onSelect: () =>
          void runAction({
            key: `db-client-${dbTargetKey(server)}-${c.id}`,
            label: c.name,
            run: () => envkit.databases.openClient(server.engine, c.id, undefined, server.instance),
          }),
      });
    } else if (c.installable) {
      items.push({
        id: `client-${c.id}`,
        label: c.name,
        hint: t('databases.installClient', { client: c.name }),
        // TablePlus opens its download page (nothing is installed by EnvKit): a link, not a download.
        icon: c.id === 'tableplus' ? 'external' : 'download',
        variant: 'ghost',
        group: 'clients',
        onSelect: () =>
          void runAction({
            key: `db-client-install-${c.id}`,
            label: c.name,
            run: async () => onClientsChanged(await envkit.databases.installClient(c.id)),
          }),
      });
    }
  }
  return items;
}
