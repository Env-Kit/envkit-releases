import { prettifyError } from '@/lib/pretty-error';
import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useParams } from 'react-router-dom';
import { Badge, Button, Callout, Empty, Hint, IconButton, Input, NewDot, Panel, Section, StatusPill } from '@/components/ui/primitives';
import { Dropdown, type DropdownOption } from '@/components/ui/Dropdown';
import { AiAnswerModal, useAiAnswer } from '@/components/AiAnswerModal';
import { Tabs, tabPanelProps } from '@/components/ui/Tabs';
import { PortChips } from '@/components/PortChips';
import { sitesOnPhp } from '@/lib/site-php';
import { EntityHeader } from '@/components/ui/EntityHeader';
import { PhpSecurityNote, phpSecuritySuffix } from '@/components/services/PhpSecurityNote';
import { ConnectCard, CONNECT_SERVICES } from '@/pages/service/ConnectCard';
import { formatServicePort, needsSystemPackage } from '@/lib/service-filters';
import { coerceWebServer, isWebServerId, webServerLabel } from '../../../shared/web-server';
import { ActionBar, type ActionBarItem } from '@/components/ui/ActionBar';
import { Icon } from '@/components/Icon';
import { mysqlCarryKind } from '@/lib/mysql-carry';
import { mayLeaveForms } from '@/lib/dirty-guard';
import { useConfirm } from '@/lib/use-confirm';
import { uninstallDataCase, uninstallOptions } from '@/lib/uninstall-plan';
import { UninstallDataChoice } from '@/pages/service/UninstallDataChoice';
import { MysqlCarryNotice } from '@/components/MysqlCarryNotice';
import { ServiceLogoTile } from '@/components/ServiceLogo';
import { useAction } from '@/lib/action';
import { badgeForRuntime, badgeForServiceDetail } from '@/lib/badge';
import { BUNDLED_RUNTIME } from '@/lib/constants';
import { mailpitPorts } from '@/lib/mailpit-ports';
import { PortHeldActions, PortHeldText } from '@/components/services/PortHeld';
import { portConflict } from '@/lib/port-conflict';
import { rereadPortHolders, usePortHolder } from '@/lib/use-port-holder';
import { envkit } from '@/lib/envkit';
import { requestSystemPathCheck } from '@/components/SystemPathCleanup';
import { tEngine } from '@/lib/engine-i18n';
import { openServiceLog } from '@/lib/logs-helpers';
import { isMariaDbVersion, mysqlEngineName, mysqlLogoId } from '@/lib/mysql-engine';
import { mysqlRepairOffer } from '@/lib/mysql-repair';
import { bundledById, runtimeStatus, useStore } from '@/lib/store';
import { planVersionSwitch } from '@/lib/version-switch';
import { mentionsCmdAutoRun, mysqlVersionErrorKey } from '@/lib/mysql-repair';
import { newestFirst, versionNames } from '@/lib/idle-versions';
import { ltrList } from '@/lib/bidi';
import { PATH_SLOT, withIsolatedPath } from '@/lib/isolated-path';
import { isDatabaseEngine, keepsActiveOnInstall as keepsActiveOnInstallFor } from '@shared/keep-active-on-install';
import { compareVersions } from '@shared/version-order';
import { useToast } from '@/lib/toast';
import type { VersionInfo } from '@/lib/types';
import { PhpSettings } from '@/pages/service/PhpSettings';
import { MysqlSettings } from '@/pages/service/MysqlSettings';
import { NginxSettings } from '@/pages/service/NginxSettings';
import { PmaSettings } from '@/pages/service/PmaSettings';
import { PgvectorCard } from '@/pages/service/PgvectorCard';
import { PostgresConfCard } from '@/pages/service/PostgresConfCard';
import { RedisSettings } from '@/pages/service/RedisSettings';
import { MemcachedSettings } from '@/pages/service/MemcachedSettings';
import { MinioSettings } from '@/pages/service/MinioSettings';
import { MercureSettings } from '@/pages/service/MercureSettings';
import { ValkeySettings } from '@/pages/service/ValkeySettings';
import { TypesenseSettings } from '@/pages/service/TypesenseSettings';
import { RustfsSettings } from '@/pages/service/RustfsSettings';
import { OpensearchSettings } from '@/pages/service/OpensearchSettings';
import { RabbitmqSettings } from '@/pages/service/RabbitmqSettings';
import { TomcatSettings } from '@/pages/service/TomcatSettings';
import { AdminerSettings } from '@/pages/service/AdminerSettings';
import { RuntimeToolSettings } from '@/pages/service/RuntimeToolSettings';
import { NodeSettings, NvmSection } from '@/pages/service/NodeSettings';
import { PackageManagers } from '@/pages/service/PackageManagers';
import { FrankenphpSettings } from '@/pages/service/FrankenphpSettings';
import { PhpCommands } from '@/pages/service/PhpCommands';
import { FtpSettings } from '@/pages/service/FtpSettings';
import { useSeenAfterVisit, useSeenFeature } from '@/lib/seen-feature';
import { configReplacesMinio, loadSiloSettings, minioStartLocked, SILO_FEATURE_ID } from '@/lib/silo';
import { APACHE_MAC_FEATURE_ID, RUST_FEATURE_ID } from '@/lib/seen-feature';
import { settingAvailable } from '@/lib/shell';
import { phpVersionStatus } from '@/lib/php-version-status';

// Services whose download URL can be derived from a typed version string (see
// src/bundled/custom-version.ts).
const CUSTOM_VERSION_SERVICES = new Set([
  'php',
  'mysql',
  'nginx',
  'mongodb',
  'postgres',
  'redis',
  'python',
  'go',
  'bun',
  'deno',
  'rust',
  'mailpit',
  'phpmyadmin',
]);

// Example version per service, shown in the custom-version hint/placeholder.
const CUSTOM_VERSION_EXAMPLE: Record<string, string> = {
  php: '8.4.21',
  mysql: '8.0.40',
  nginx: '1.27.3',
  mongodb: '7.0.14',
  redis: '8.8.0',
  postgres: '18.4',
  python: '3.14.6',
  go: '1.27.1',
  bun: '1.4.2',
  deno: '2.9.6',
  rust: '1.99.1',
  mailpit: '1.21.8',
  phpmyadmin: '5.2.3',
  rustfs: '1.0.6',
  mercure: '1.1.2',
  caddy: '2.11.4',
};

export function ServiceDetail() {
  const { t } = useTranslation();
  const { id = '' } = useParams();
  const { runAction, isBusy } = useAction();
  const { confirm, choose, dialog: confirmDialog } = useConfirm();
  const toast = useToast();
  const {
    status,
    config,
    starting,
    rowErrors,
    installProgress,
    refresh,
    setRowError,
    clearRowError,
  } = useStore();

  const svc = bundledById(status, id);
  const runtime = BUNDLED_RUNTIME[id];
  const rt = runtimeStatus(status, runtime ?? id);

  const [selected, setSelected] = useState('');
  const [customVersion, setCustomVersion] = useState('');
  const [onDisk, setOnDisk] = useState<string[]>([]);
  const [info, setInfo] = useState<VersionInfo | null>(null);
  /** The active version's folder: the header's, whatever version is picked. */
  const [activePath, setActivePath] = useState('');
  /** The user chose a version: the page must not choose another one for them. */
  const picked = useRef(false);
  // Windows: the Node nvm-windows has active, next to EnvKit's own.
  const [nodeVersion, setNodeVersion] = useState<string | null>(null);
  const [tab, setTab] = useState<'settings' | 'versions'>('settings');

  // Opening SILO's page clears its "new" dot on the Services card.
  const { markSeen: markSiloSeen } = useSeenFeature(SILO_FEATURE_ID);
  // b54 (#155): "Make default" on Services → PHP → Versions.
  const { seen: phpMakeDefaultSeen, markSeen: markPhpMakeDefaultSeen } = useSeenFeature('feat-php-make-default');
  // The new app's typed versions (Service → Settings → Custom version, from the upstream's GitHub).
  const { seen: typedVersionSeen, markSeen: markTypedVersionSeen } = useSeenAfterVisit('feat-service-typed-version', !!svc?.typedVersions);
  // The MySQL/MariaDB data carry (Update keeps the databases, Copy databases and switch).
  const { seen: mysqlCarrySeen, markSeen: markMysqlCarrySeen } = useSeenFeature('feat-mysql-carry-data');
  // PostgreSQL: Update to a newer minor / Upgrade to a newer major WITH the databases (#253).
  const { seen: pgUpgradeSeen, markSeen: markPgUpgradeSeen } = useSeenFeature('feat-pg-upgrade');
  // #155: PHP version picker on Services → PHP → Settings (new after 0.33.0-beta.56).
  const { seen: phpSettingsVersionSeen, markSeen: markPhpSettingsVersionSeen } = useSeenFeature('feat-php-settings-version');
  // Another program holds this database's or cache's port: the free one to offer instead.
  const { seen: otherPortSeen, markSeen: markOtherPortSeen } = useSeenFeature('feat-service-other-port');
  const heldPort = portConflict(rowErrors.get(id), rt.state === 'error' ? rt.message : null);
  const holder = usePortHolder(heldPort?.port ?? null, id);
  const other = holder?.other ?? null;
  const otherPort = other?.port ?? null;
  // The Settings tab's cards read the ports when they mount; a move remounts them, or Copy .env
  // would give the old port and Save would write it back.
  const [portMoves, setPortMoves] = useState(0);
  /** The way out of a taken port that is under way, shown in the failure's place. */
  const [portStep, setPortStep] = useState<{ id: string; text: string } | null>(null);
  // Opening Rust's page clears its "new" dot on the Services card.
  const { markSeen: markRustSeen } = useSeenFeature(RUST_FEATURE_ID);
  // Opening Apache's page on a Mac clears its "new" dot (Apache on macOS, new app).
  const { markSeen: markApacheMacSeen } = useSeenFeature(APACHE_MAC_FEATURE_ID);
  useEffect(() => {
    if (id === 'silo') markSiloSeen();
    if (id === 'rust') markRustSeen();
    if (id === 'apache' && envkit.platform === 'darwin') markApacheMacSeen();
  }, [id, markSiloSeen, markRustSeen, markApacheMacSeen]);

  // "Explain with AI" on a failed start: the connected agent reads the
  // error + the engine's diagnosis and answers without tools.
  const aiAnswer = useAiAnswer();
  // New in 0.33.0-beta.54. Remove two releases later. Shown with a failure only.
  const explainNew = useSeenAfterVisit(
    'feat-ai-explain-service',
    Boolean(runtime && (rowErrors.get(id) || (rt.state === 'error' && rt.message))),
  );

  // Reset when switching services.
  useEffect(() => {
    setSelected('');
    setInfo(null);
    setOnDisk([]);
    setActivePath('');
    picked.current = false;
    setTab('settings');
  }, [id]);

  // nvm is Windows-only (nvm-windows); on macOS/Linux there is only EnvKit's own Node.
  useEffect(() => {
    if (id !== 'nodejs' || envkit.platform !== 'win32') return;
    let alive = true;
    void (async () => {
      try {
        const nvm = await envkit.node.nvmStatus();
        if (alive) setNodeVersion(nvm.installed ? (nvm.current ?? null) : null);
      } catch {
        // ignore — leave previous state
      }
    })();
    return () => {
      alive = false;
    };
  }, [id, status]);

  // Default the version selection once the service is known.
  useEffect(() => {
    if (svc && !selected) setSelected(svc.installedVersion || svc.latestVersion || svc.versions[0]?.version || '');
  }, [svc, selected]);

  // Load on-disk versions + info for the selected version.
  useEffect(() => {
    if (!selected) return;
    let alive = true;
    void (async () => {
      const active = bundledById(status, id)?.installedVersion;
      const [disk, vinfo, ainfo] = await Promise.all([
        envkit.services.installedVersions(id),
        envkit.services.versionInfo(id, selected) as Promise<VersionInfo>,
        active && active !== selected ? (envkit.services.versionInfo(id, active) as Promise<VersionInfo>).catch(() => null) : null,
      ]);
      if (!alive) return;
      setOnDisk(disk);
      setInfo(vinfo);
      setActivePath([vinfo, ainfo].find((v) => v?.active)?.path ?? '');
    })();
    return () => {
      alive = false;
    };
  }, [id, selected, status]);

  // No version active but some installed (the active one was uninstalled): offer the newest of
  // those, not an install of the catalog's latest.
  const idleKey = svc && !svc.installed ? newestFirst(onDisk).join(' ') : '';
  useEffect(() => {
    const first = idleKey.split(' ')[0];
    if (first && !picked.current) setSelected(first);
  }, [idleKey]);

  // Hooks stay above the early return below: `svc` is undefined until status loads (React #310).
  // Linux distribution PHP: the newest is always the default; no "Make default".
  const [phpDefaultFixed, setPhpDefaultFixed] = useState(false);
  useEffect(() => {
    if (id !== 'php') return;
    void (envkit.php.defaultFixed?.() ?? Promise.resolve(false)).then(setPhpDefaultFixed, () => undefined);
  }, [id]);

  if (!svc) return <Empty>{t('serviceDetail.unknownService')}</Empty>;

  // The "mysql" service ships two engines under one id — MariaDB (10.x/11.x) and
  // Oracle MySQL (8.x) — but the catalog name is service-level ("MariaDB"), so
  // every action label read "MariaDB" even with a MySQL 8 version selected
  // (envkit-releases: wrong service name in install/update messages). Name the
  // engine the label actually refers to.
  const isMariaVersion = isMariaDbVersion;
  const nameForVersion = (v: string | undefined | null) =>
    id === 'mysql' && v ? mysqlEngineName(v) : svc.name;

  const progress = installProgress[id];
  const installing = Boolean(progress);
  const isStarting = starting.has(id);
  const errText = rowErrors.get(id);
  const activeVer = svc.installed ? svc.installedVersion : undefined;

  const nodeOnWindows = id === 'nodejs' && envkit.platform === 'win32';
  // Built into the engine (the FTP server): no versions to pick or install, only its settings.
  const builtIn = id === 'ftp';
  // The header is about the service and its ACTIVE version; the version picked below never changes
  // it. EnvKit's own Node first, nvm's only when there is no other (as on the Services card).
  const nvmNode = nodeOnWindows ? (nodeVersion ?? '').replace(/^v/, '') : '';
  const headerInstalled = builtIn || svc.installed || Boolean(nvmNode);
  const headerVersion = activeVer ?? (nvmNode ? `${nvmNode} (nvm)` : '');
  /** Installed versions while none is active, newest first. PHP without a default has its own note. */
  const idle = headerInstalled || svc.noDefault ? [] : newestFirst(onDisk);

  // ----- runtime badge
  const badge = badgeForServiceDetail(rt, t, { installed: headerInstalled, idle: idle.length > 0, starting: isStarting, error: Boolean(errText) });


  // After "Switch to SILO" the engine refuses to start MinIO: Start is off with
  // the reason, and a version switch only changes the active version.
  const startLocked = minioStartLocked(id, configReplacesMinio(config), rt.state === 'running');

  // ----- runtime start/stop (version-aware)
  const startDetail = async () => {
    if (!info) throw new Error(t('serviceDetail.serviceNotFound'));
    if (!info.installed) throw new Error(t('serviceDetail.versionNotInstalled', { version: selected }));
    // Runtime-less services (Adminer, phpMyAdmin, Node.js, Go, Bun, Deno,
    // Python) have no BUNDLED_RUNTIME entry; this used to throw "service not
    // found" before setActive ran, so their versions could never be switched
    // (envkit-releases #125). See planVersionSwitch.
    const plan = planVersionSwitch({
      runtime,
      active: !!info.active,
      running: rt.state === 'running',
    });
    if (plan.setActive) await envkit.services.setActive(id, selected);
    if (!runtime || startLocked) return;
    if (plan.restart) {
      await envkit.service.restart(runtime);
    } else if (plan.start) {
      await envkit.service.start(runtime);
    }
  };
  const stopDetail = async () => {
    if (!runtime) throw new Error(t('serviceDetail.serviceNotFound'));
    if (!info) throw new Error(t('serviceDetail.serviceNotFound'));
    if (rt.state !== 'running') return;
    if (!info.active) {
      throw new Error(
        t('serviceDetail.otherVersionRunning', {
          version: activeVer ?? t('serviceDetail.anotherVersion'),
        }),
      );
    }
    await envkit.service.stop(runtime);
  };

  const runRuntime = (verb: 'Start' | 'Stop') =>
    runAction({
      key: `${id}-${verb}`,
      portShownOnPage: true,
      label:
        verb === 'Start'
          ? t('serviceDetail.startLabel', { name: nameForVersion(selected) })
          : t('serviceDetail.stopLabel', { name: nameForVersion(activeVer) }),
      run: async () => {
        try {
          if (verb === 'Start') await startDetail();
          else await stopDetail();
          clearRowError(id);
        } catch (err) {
          setRowError(id, prettifyError(err));
          throw err;
        } finally {
          await refresh();
        }
      },
    });

  // ----- the port is another program's: move this service to a free one and start it
  const runOtherPort = (port: number) =>
    runAction({
      key: `${id}-other-port`,
      label: t('serviceDetail.portHeld.use', { port }),
      successToast: false,
      run: async () => {
        if (!other || !runtime) return;
        markOtherPortSeen();
        setPortStep({ id, text: t('serviceDetail.portHeld.moving', { name: nameForVersion(activeVer), port }) });
        try {
          await envkit.ports.set(other.patch);
          await envkit.service.start(runtime);
          clearRowError(id);
          toast.success(t(other.https ? 'serviceDetail.portHeld.movedWeb' : 'serviceDetail.portHeld.moved', { name: nameForVersion(activeVer), port: other.https ?? port }));
        } catch (err) {
          setRowError(id, prettifyError(err));
          rereadPortHolders();
          throw err;
        } finally {
          await refresh();
          setPortStep(null);
          setPortMoves((n) => n + 1);
        }
      },
    });

  // The move reads the settings forms again (portMoves): ask before unsaved edits go.
  const moveToOtherPort = async () => {
    if (otherPort !== null && (await mayLeaveForms(confirm, t))) await runOtherPort(otherPort);
  };

  // ----- close the program that has the port, then start this service
  const runCloseHolder = () =>
    runAction({
      key: `${id}-close-holder`,
      label: t('serviceDetail.portHeld.closeStart', { app: holder?.app ?? '' }),
      successToast: false,
      run: async () => {
        if (!heldPort || !holder?.exe || !runtime) return;
        markOtherPortSeen();
        setPortStep({ id, text: t('serviceDetail.portHeld.closing', { app: holder.app, name: nameForVersion(activeVer) }) });
        try {
          await envkit.ports.close?.(heldPort.port, holder.exe, holder.pid);
          await envkit.service.start(runtime);
          clearRowError(id);
        } catch (err) {
          setRowError(id, prettifyError(err));
          rereadPortHolders();
          throw err;
        } finally {
          await refresh();
          setPortStep(null);
        }
      },
    });

  // ----- per-version PHP start/stop (#44)
  // Isolated (non-default) versions run their own php-cgi on a sticky port and
  // report status as `php-fpm-<version>` (classic) or `php-<version>` (new app) in the
  // snapshot, matched by phpVersionStatus; the default version is
  // the shared php-fpm service. Both go through php.startVersion/stopVersion —
  // the engine routes the default to whole-PHP start/stop.
  // Linux distribution PHP: the newest is always the default; no "Make default".
  const phpVersions =
    id === 'php'
      ? [...onDisk].sort((a, b) =>
          a === activeVer ? -1 : b === activeVer ? 1 : compareVersions(a, b),
        )
      : [];
  /** Set to this version, whatever they run: what "Move sites" moves. */
  const sitesOnVersion = (ver: string) =>
    (status?.sites ?? []).filter((s) => s.enabled !== false && s.php_version === ver).length;
  const runPhpVersion = (ver: string, verb: 'Start' | 'Stop') =>
    runAction({
      key: `php-ver-${ver}-${verb}`,
      label:
        verb === 'Start'
          ? t('serviceDetail.startLabel', { name: `PHP ${ver}` })
          : t('serviceDetail.stopLabel', { name: `PHP ${ver}` }),
      run: async () => {
        try {
          if (verb === 'Start') await envkit.php.startVersion(ver);
          else await envkit.php.stopVersion(ver);
        } finally {
          await refresh();
        }
      },
    });

  // #153: install the newer patch of this branch, keep its php.ini/extensions, move its sites.
  const updatePhpPatch = async (from: string, to: string) => {
    const ok = await confirm({
      title: t('phpSecurity.updateTitle', { from, to }),
      // The default version also serves every site without its own PHP version.
      message: t('phpSecurity.updateConfirm', {
        from,
        to,
        sites:
          from === activeVer
            ? sitesOnPhp(status?.sites ?? [], from, true).length
            : sitesOnVersion(from),
      }),
      confirmLabel: t('phpSecurity.updateButton', { version: to }),
    });
    if (!ok) return;
    await runAction({
      key: `php-update-${from}`,
      label: t('phpSecurity.updateButton', { version: to }),
      run: async () => {
        try {
          await envkit.services.updatePhpPatch(from, to);
        } finally {
          await refresh();
        }
      },
    });
  };

  // #153: the fixing patch is already installed. Move the old version's sites to it.
  const movePhpSites = async (from: string, to: string) => {
    const count = sitesOnVersion(from);
    const ok = await confirm({
      title: t('phpSecurity.moveTitle', { to }),
      message: t('phpSecurity.moveConfirm', { count, from, to }),
      confirmLabel: t('phpSecurity.moveButton', { count, version: to }),
    });
    if (!ok) return;
    await runAction({
      key: `php-update-${from}`,
      label: t('phpSecurity.moveButton', { count, version: to }),
      run: async () => {
        try {
          await envkit.services.movePhpSites(from, to);
        } finally {
          await refresh();
        }
      },
    });
  };
  // ... or, when the old version is the default, make the fixing one the default.
  const makePhpDefault = async (from: string, to: string) => {
    const ok = await confirm({
      title: t('phpSecurity.makeDefaultTitle', { to }),
      message: t('phpSecurity.makeDefaultConfirm', { from, to }),
      confirmLabel: t('phpSecurity.makeDefaultButton', { version: to }),
    });
    if (!ok) return;
    await runAction({
      key: `php-update-${from}`,
      label: t('phpSecurity.makeDefaultButton', { version: to }),
      run: async () => {
        try {
          await envkit.services.setActive('php', to);
          requestSystemPathCheck();
        } finally {
          await refresh();
        }
      },
    });
  };

  // #155: pick the default PHP right on the Versions list — each non-default
  // row offers "Make default" (envkit.php.setDefault).
  const setPhpDefault = async (to: string) => {
    markPhpMakeDefaultSeen();
    const from = activeVer;
    const ok = await confirm({
      title: t('phpSecurity.makeDefaultTitle', { to }),
      // No default PHP right now (none could start): there is no "from" to switch away from.
      message: from ? t('phpSecurity.makeDefaultConfirm', { from, to }) : t('phpSecurity.makeDefaultConfirmNone', { to }),
      confirmLabel: t('phpSecurity.makeDefaultButton', { version: to }),
    });
    if (!ok) return;
    await runAction({
      key: `php-default-${to}`,
      label: t('phpSecurity.makeDefaultButton', { version: to }),
      run: async () => {
        try {
          await envkit.php.setDefault(to);
          requestSystemPathCheck();
        } finally {
          await refresh();
        }
      },
    });
  };

  // ----- several MySQL/MariaDB versions at once (#105)
  // The active version is the `mysql` service on the main port; any other
  // installed version can run next to it on its own sticky port (status entry
  // `mysql-<version>`). Shown once there's more than one version to run.
  const mysqlCfg = config?.services?.mysql as
    | { port?: number; instances?: Record<string, { port: number; autostart?: boolean }> }
    | undefined;
  const mysqlRunVersions =
    id === 'mysql' && onDisk.length > 1
      ? [...onDisk].sort((a, b) =>
          a === activeVer ? -1 : b === activeVer ? 1 : compareVersions(a, b),
        )
      : [];
  const runMysqlVersion = (ver: string, verb: 'Start' | 'Stop') =>
    runAction({
      key: `mysql-ver-${ver}-${verb}`,
      label:
        verb === 'Start'
          ? t('serviceDetail.startLabel', { name: `${mysqlEngineName(ver)} ${ver}` })
          : t('serviceDetail.stopLabel', { name: `${mysqlEngineName(ver)} ${ver}` }),
      run: async () => {
        try {
          if (verb === 'Start') await envkit.mysql.startVersion(ver);
          else await envkit.mysql.stopVersion(ver);
          clearRowError(mysqlVersionErrorKey(ver));
        } catch (err) {
          // Shown on the version's own row (with "Fix cmd AutoRun" when that is
          // the cause), not only in a toast that disappears.
          if (verb === 'Start') setRowError(mysqlVersionErrorKey(ver), prettifyError(err));
          throw err;
        } finally {
          await refresh();
        }
      },
    });

  // MySQL that still won't start after the generic repair: offer to reset the
  // data folder ONLY when it holds no user schema (main-process check, re-run
  // before acting). With real databases, show the exact error + manual guide.
  // Returns true when it took over the outcome.
  const offerMysqlFreshRepair = async (): Promise<boolean> => {
    let check: Awaited<ReturnType<typeof envkit.mysql.freshRepairCheck>>;
    try {
      check = await envkit.mysql.freshRepairCheck();
    } catch {
      return false;
    }
    if (check.running) return false;
    if (!check.eligible) {
      if (!check.guide) return false;
      setRowError(id, check.guide);
      toast.error(t('serviceDetail.mysqlHasUserData'), { reported: false });
      return true;
    }
    const ok = await confirm({
      title: t('serviceDetail.mysqlReinitTitle'),
      message: t('serviceDetail.mysqlReinitConfirm', { dir: check.dataDir }),
      confirmLabel: t('serviceDetail.mysqlReinitAction'),
    });
    if (!ok) return false;
    const r = await envkit.mysql.reinitFreshDataDir();
    if (r.started) {
      clearRowError(id);
      toast.success(
        r.movedTo
          ? t('serviceDetail.mysqlReinitDone', { dir: r.movedTo })
          : t('serviceDetail.mysqlReinitDoneFresh'),
      );
    } else {
      const msg = r.error ?? t('serviceDetail.repairFailed');
      setRowError(id, msg);
      toast.error(msg);
    }
    return true;
  };

  // Files of the server's own install are gone (an antivirus removed server.dll): bring that
  // version's files back. Its data folder is left alone. Returns true when it took over.
  const offerMysqlReinstall = async (version: string): Promise<boolean> => {
    if (!envkit.mysql.reinstallFiles) return false;
    const name = `${mysqlEngineName(version)} ${version}`;
    const ok = await confirm({
      title: t('serviceDetail.mysqlReinstallTitle', { name }),
      message: t('serviceDetail.mysqlReinstallConfirm', { name }),
      confirmLabel: t('serviceDetail.mysqlReinstallAction'),
    });
    if (!ok) return false;
    const r = await envkit.mysql.reinstallFiles(version);
    if (r.started) {
      clearRowError(id);
      toast.success(t('serviceDetail.mysqlReinstallDone', { name }));
    } else {
      const msg = r.error ?? t('serviceDetail.repairFailed');
      setRowError(id, msg);
      toast.error(msg);
    }
    return true;
  };

  // ----- intelligent self-heal for a failed start
  const runRepair = () =>
    runAction({
      key: `${id}-repair`,
      label: t('serviceDetail.repairLabel', { name: nameForVersion(activeVer ?? selected) }),
      successToast: false,
      run: async () => {
        let res = (await envkit.service.repair(runtime)).result;
        const conflict = res.diagnosis.issues.find(
          (i) => i.kind === 'port-conflict' && i.conflictPid,
        );
        // Only when the engine can stop it (an EnvKit leftover); a foreign program or a data
        // server is kept, and its reason is shown below instead of a button that does nothing.
        if (!res.started && conflict && res.conflictKillable !== false) {
          const ok = await confirm({
            title: t('confirm2.repairKillTitle'),
            message: t('serviceDetail.repairKillConfirm', {
              process: conflict.conflictProcess ?? 'another process',
              port: conflict.port ?? '',
            }),
            confirmLabel: t('confirm2.repairKillAction'),
          });
          if (ok) res = (await envkit.service.repair(runtime, true)).result;
        }
        // Whether the server's own programs work decides between bringing them back and a new
        // data folder: a reset can't fix a missing file.
        const program =
          runtime === 'mysql' && !res.started
            ? (await envkit.mysql.freshRepairCheck().catch(() => undefined))?.program
            : undefined;
        const offer = runtime === 'mysql' && !res.started ? mysqlRepairOffer(program, res.diagnosis, res.error) : null;
        if (res.started) {
          clearRowError(id);
          toast.success(
            t('serviceDetail.repaired', { fixes: res.applied.join(', ') || 'restarted' }),
          );
        } else if (offer === 'reinstall' && program?.version && (await offerMysqlReinstall(program.version))) {
          // handled: the files are back, or why the server still doesn't start is shown
        } else if (
          // Only a data-folder failure: a reset can't fix a port conflict,
          // a missing VC++ runtime or a bad binary.
          offer === 'reset' &&
          (await offerMysqlFreshRepair())
        ) {
          // handled: reset a schema-less data folder, or showed the manual guide
        } else {
          const msg =
            res.conflictNotStopped ?? (program?.reinstall ? program.message : res.error) ?? program?.message ?? res.diagnosis.issues.map((i) => i.message).join('; ');
          setRowError(id, msg || t('serviceDetail.repairFailed'));
          toast.error(msg || t('serviceDetail.repairFailed'));
        }
        await refresh();
      },
    });

  // ----- broken cmd.exe AutoRun (Windows): the database setup tools run
  // through cmd.exe, and a command in its AutoRun that prints an error breaks
  // them. The main process repairs EnvKit's own Clink entry by itself; anything
  // else is changed only after the user sees the exact value and confirms.
  const runFixCmdAutoRun = (errorKey: string = id) =>
    runAction({
      key: `${id}-autorun`,
      label: t('serviceDetail.autoRunFix'),
      successToast: false,
      run: async () => {
        const st = await envkit.service.cmdAutoRunStatus();
        if (!st.supported) return;
        if (!st.noisy || st.changes.length === 0) {
          clearRowError(errorKey);
          toast.success(t('serviceDetail.autoRunNothingToChange'));
          return;
        }
        const code = 'block break-all rounded bg-background/60 px-2 py-1 font-mono text-xs text-foreground select-text';
        const ok = await confirm({
          title: t('serviceDetail.autoRunFixTitle'),
          variant: 'danger',
          confirmLabel: t('serviceDetail.autoRunFixAction'),
          message: (
            <span className="block space-y-3">
              <span className="block">{t('serviceDetail.autoRunFixIntro')}</span>
              {st.changes.map((c) => (
                <span key={c.hive} className="block space-y-1">
                  <span dir="ltr" className="block font-mono text-xs text-text-muted select-text">{c.key}</span>
                  <span className="block text-xs">{t('serviceDetail.autoRunCurrent')}</span>
                  <code dir="ltr" className={code}>{c.before}</code>
                  <span className="block text-xs">{t('serviceDetail.autoRunAfter')}</span>
                  {c.after === null ? (
                    <span className="block text-xs italic">{t('serviceDetail.autoRunRemoved')}</span>
                  ) : (
                    <code dir="ltr" className={code}>{c.after}</code>
                  )}
                </span>
              ))}
              {st.probeOutput && (
                <span className="block space-y-1">
                  <span className="block text-xs">{t('serviceDetail.autoRunPrints')}</span>
                  <code dir="ltr" className={code}>{st.probeOutput}</code>
                </span>
              )}
              <span className="block text-xs">{t('serviceDetail.autoRunBackupNote')}</span>
            </span>
          ),
        });
        if (!ok) return;
        const r = await envkit.service.fixCmdAutoRun(st.changes.map((c) => ({ hive: c.hive, before: c.before })));
        if (r.ok && !r.stillNoisy) {
          clearRowError(errorKey);
          toast.success(t('serviceDetail.autoRunFixed', { file: r.backupFile ?? '' }));
        } else {
          toast.error(r.error ?? t('serviceDetail.autoRunStillNoisy'));
        }
        await refresh();
      },
    });

  // ----- install / update / uninstall
  // Distinct key per operation so only the button that STARTED the work shows a
  // spinner; the others are merely disabled while `installing` (issue report:
  // during the post-install auto-start, Update/Uninstall/Install all appeared
  // to be loading at once).
  const runInstall = (op: 'install' | 'update' | 'uninstall' | 'custom', label: string, fn: () => Promise<unknown>) =>
    runAction({ key: `${op}-${id}`, label, successToast: false, run: fn });
  const opBusy = (op: 'install' | 'update' | 'uninstall' | 'custom') => isBusy(`${op}-${id}`);
  // Uninstall ONE version (scoped to that version's folder; the others stay). `key` keeps
  // the spinner on the button that started it (the header action or a PHP security note).
  const uninstallVersion = async (ver: string, key: string) => {
    const label = `${nameForVersion(ver)} ${ver}`;
    const dataService = isDatabaseEngine(id) || id === 'redis';
    // The new app says where the data folder is and where it goes; the classic one (no plan)
    // keeps its generic line. A failed plan read never blocks the uninstall.
    // The sites pinned to this PHP, by name: they would run on another version without a word.
    const pinned = id === 'php' ? (status?.sites ?? []).filter((s) => s.php_version === ver).map((s) => s.hostname || s.name) : [];
    const plan = dataService ? await envkit.services.uninstallPlan?.(id, ver).catch(() => null) : null;
    const dataCase = uninstallDataCase(plan, envkit.platform === 'win32' ? '\\' : '/');
    let deleteTicked = false;
    const ok = await confirm({
      title: t('confirm2.uninstallTitle', { name: label }),
      // Database engines (and Redis) keep data in the version's folder: it is moved aside, not
      // deleted, unless the user ticks "Also delete its data".
      message: plan ? (
        <UninstallDataChoice name={label} dataCase={dataCase} onDeleteChange={(on) => { deleteTicked = on; }} />
      ) : (
        <>
          {t(dataService ? 'serviceDetail.confirmUninstallData' : 'serviceDetail.confirmUninstall', { name: label })}
          {pinned.length > 0 && (
            <span className="mt-2 block">{t('serviceDetail.uninstallSites', { version: ver, sites: ltrList(pinned) })}</span>
          )}
        </>
      ),
      confirmLabel: t('serviceDetail.uninstall'),
    });
    if (!ok) return;
    const opts = uninstallOptions(dataCase, deleteTicked);
    void runAction({
      key,
      label: t('serviceDetail.uninstallLabel', { name: label }),
      successToast: false,
      run: async () => {
        await (opts.deleteData ? envkit.services.uninstall(id, ver, opts) : envkit.services.uninstall(id, ver));
        // What was picked is gone: with other versions installed, the page picks one of them again.
        picked.current = false;
      },
    });
  };

  // Services with per-version data (MySQL/MariaDB, PostgreSQL, MongoDB,
  // Meilisearch, MinIO, Valkey, Typesense, RustFS — shared/keep-active-on-install)
  // install side by side: with a version active, a new one installs idle and the
  // running service keeps its data. Each version has its own data folder, so
  // switching is an explicit, explained step. Database engines talk about
  // "databases", the rest about "data".
  const keepsActiveOnInstall = keepsActiveOnInstallFor(id);
  const sideKey = (name: string) => `serviceDetail.${isDatabaseEngine(id) ? 'db' : 'svc'}${name}`;
  const versionName = (v: string) => `${nameForVersion(v)} ${v}`;
  const dataDirOf = (installPath: string) =>
    `${installPath}${envkit.platform === 'win32' ? '\\' : '/'}data`;
  const installVersion = async (version: string) => {
    const before = activeVer;
    await envkit.services.install(id, version);
    if (keepsActiveOnInstall && before && before !== version) {
      toast.info(
        t(sideKey('InstalledSideBySide'), { version: versionName(version), active: versionName(before) }),
      );
    }
  };
  // The data folder is a long Windows path: rendered LTR-isolated and breakable
  // in both the hint and the confirm, so it can't overflow an RTL dialog.
  const dbVersionNote =
    !keepsActiveOnInstall || !info || !activeVer || !selected || selected === activeVer
      ? null
      : !info.installed
        ? t(sideKey('InstallSideBySide'), { version: versionName(selected), active: versionName(activeVer) })
        : withIsolatedPath(
            [
              t(sideKey('SwitchHint'), {
                version: versionName(selected),
                active: versionName(activeVer),
                dir: PATH_SLOT,
              }),
              id === 'mysql' ? t('serviceDetail.dbRunAlongsideHint') : '',
            ]
              .filter(Boolean)
              .join(' '),
            info.path ? dataDirOf(info.path) : '',
          );
  // MySQL/MariaDB: `selected` takes over the active version's databases (a patch update, or a
  // newer line of the same family): envkitd copies them, upgrades them, makes `selected` active,
  // and rolls back to the active version on any failure (services.carryMysqlData).
  // Only where envkitd can do it (the Tauri app; the classic build has no carryMysqlData).
  const canCarry = typeof envkit.services.carryMysqlData === 'function';
  const carryKind = id === 'mysql' && canCarry ? mysqlCarryKind(activeVer, selected) : null;
  const activeDataDir = async () => {
    if (!activeVer) return '';
    const a = (await envkit.services.versionInfo(id, activeVer).catch(() => null)) as VersionInfo | null;
    return a?.path ? dataDirOf(a.path) : '';
  };
  const carryMysql = async (to: string) => {
    if (!activeVer) return;
    const from = activeVer;
    markMysqlCarrySeen();
    await runInstall('update', t('serviceDetail.dbCarryLabel', { version: versionName(to) }), async () => {
      const r = await envkit.services.carryMysqlData!(from, to);
      toast.success(t('serviceDetail.dbCarryDone', { version: versionName(to) }));
      if (r.droppedOptions?.length) {
        toast.info(t('serviceDetail.dbCarryDropped', { version: versionName(to), options: r.droppedOptions.join(', ') }));
      }
      for (const w of r.warnings ?? []) toast.info(w);
    });
  };
  // envkitd's checks before asking: the sentence about the space the copy needs (or that the
  // free space couldn't be read), or why the move is refused. A blocking refusal (an earlier move
  // isn't finished, another operation holds MySQL) stops every switch, not only the copy.
  type CarryCheck = { space: string } | { refused: string; blocking: boolean };
  const carryCheck = async (): Promise<CarryCheck> => {
    if (!activeVer || !envkit.services.carryMysqlCheck) return { space: '' };
    try {
      const c = await envkit.services.carryMysqlCheck(activeVer, selected);
      if (c.refused) return { refused: c.refused, blocking: !!c.blocking };
      const need = Math.ceil((c.need ?? 0) / 1_048_576);
      return {
        space:
          c.free == null
            ? t('serviceDetail.dbCarrySpaceUnknown', { need })
            : t('serviceDetail.dbCarrySpace', { need, free: Math.floor(c.free / 1_048_576) }),
      };
    } catch (e) {
      return { refused: e instanceof Error ? e.message : String(e), blocking: true };
    }
  };
  const updateMysqlKeepingData = async () => {
    if (!activeVer) return;
    const check = await carryCheck();
    if ('refused' in check) {
      toast.error(check.refused);
      return;
    }
    const space = check.space;
    const ok = await confirm({
      title: t('serviceDetail.dbCarryTitle', { active: versionName(activeVer), version: versionName(selected) }),
      message: withIsolatedPath(
        `${t('serviceDetail.dbCarryConfirm', { active: versionName(activeVer), version: versionName(selected), dir: PATH_SLOT })} ${space}`.trim(),
        await activeDataDir(),
      ),
      confirmLabel: t('serviceDetail.dbCarryButton'),
      variant: 'primary',
    });
    if (ok) await carryMysql(selected);
  };
  // PostgreSQL (envkit-releases#253): the newer minor of the active major (Update: the cluster is
  // copied to it) and the newest higher major (Upgrade: pg_upgrade in copy mode), both offered by
  // envkitd's status and only ever run after this confirm. The old data folder is never changed.
  const canPgMove = id === 'postgres' && typeof envkit.services.pgUpdateMinor === 'function' && !!activeVer;
  const pgMinor = canPgMove ? svc?.patchUpdate : undefined;
  const pgMajor = canPgMove ? svc?.majorUpgrade : undefined;
  const pgMove = async (kind: 'minor' | 'major', to: string) => {
    if (!activeVer) return;
    const from = activeVer;
    markPgUpgradeSeen();
    const c = await envkit.services.pgUpgradeCheck!(from, to).catch((e: unknown) => ({
      refused: e instanceof Error ? e.message : String(e),
    }));
    if (c.refused) {
      toast.error(c.refused);
      return;
    }
    const check = c as { need?: number; free?: number | null; dataDir?: string };
    const need = Math.ceil((check.need ?? 0) / 1_048_576);
    const space =
      check.free == null
        ? t('serviceDetail.dbCarrySpaceUnknown', { need })
        : t('serviceDetail.dbCarrySpace', { need, free: Math.floor(check.free / 1_048_576) });
    const major = to.split('.')[0];
    const vars = { active: versionName(from), version: versionName(to), major, dir: PATH_SLOT };
    const ok = await confirm({
      title: kind === 'minor' ? t('serviceDetail.dbCarryTitle', vars) : t('serviceDetail.pgUpgradeTitle', vars),
      message: withIsolatedPath(
        `${t(kind === 'minor' ? 'serviceDetail.pgUpdateConfirm' : 'serviceDetail.pgUpgradeConfirm', vars)} ${space}`.trim(),
        check.dataDir ?? '',
      ),
      confirmLabel: t(kind === 'minor' ? 'serviceDetail.dbCarryButton' : 'serviceDetail.pgUpgradeConfirmButton'),
      variant: 'primary',
    });
    if (!ok) return;
    await runAction({
      key: `pg-${kind}-${id}`,
      label: t('serviceDetail.dbCarryLabel', { version: versionName(to) }),
      successToast: false,
      run: async () => {
        const r =
          kind === 'minor'
            ? await envkit.services.pgUpdateMinor!(from, to)
            : await envkit.services.pgUpgradeMajor!(from, to);
        toast.success(t('serviceDetail.pgMoveDone', { version: versionName(to), dir: r.oldDataDir }));
        for (const w of r.warnings ?? []) toast.info(w);
      },
    });
  };
  const switchVersion = async () => {
    // A newer version of the same family: offer to bring the databases along. Never for a
    // downgrade or the other family; the plain confirm below says they stay behind.
    // A move the pre-check refuses is not offered: the plain switch below says why, and each
    // version keeps its own data. A blocking refusal stops here with its message.
    const check = carryKind && activeVer && info?.installed ? await carryCheck() : null;
    if (check && 'refused' in check && check.blocking) {
      toast.error(check.refused);
      return;
    }
    const refusedNote = check && 'refused' in check ? t('serviceDetail.dbCarryRefusedNote', { reason: check.refused }) : '';
    if (carryKind && activeVer && info?.installed && check && 'space' in check) {
      const answer = await choose({
        title: t('serviceDetail.dbSwitchTitle', { version: versionName(selected) }),
        message: withIsolatedPath(
          `${t('serviceDetail.dbSwitchCarryConfirm', { version: versionName(selected), active: versionName(activeVer), dir: PATH_SLOT })} ${check.space}`.trim(),
          await activeDataDir(),
        ),
        altLabel: t('serviceDetail.dbSwitchOwnDataButton'),
        confirmLabel: t('serviceDetail.dbSwitchCopyButton'),
        variant: 'primary',
      });
      markMysqlCarrySeen();
      if (answer === 'confirm') await carryMysql(selected);
      else if (answer === 'alt') await runRuntime('Start');
      return;
    }
    if (keepsActiveOnInstall && activeVer && info?.installed) {
      const ok = await confirm({
        title: t('serviceDetail.dbSwitchTitle', { version: versionName(selected) }),
        message: withIsolatedPath(
          `${refusedNote} ${t(sideKey('SwitchConfirm'), {
            version: versionName(selected),
            active: versionName(activeVer),
            dir: PATH_SLOT,
          })}`.trim(),
          info.path ? dataDirOf(info.path) : '',
        ),
        confirmLabel: t('serviceDetail.switchToVersion', { version: selected }),
      });
      if (!ok) return;
    }
    await runRuntime('Start');
  };

  const versionLabel = !info
    ? ''
    : !info.installed
      ? t('serviceDetail.versionNotInstalledHint', { version: selected })
      : info.active
        ? t('serviceDetail.settingsActive', { version: selected })
        : t('serviceDetail.settingsInstalled', { version: selected });


  const versionOption = (v: { version: string; label: string }, group?: string): DropdownOption => {
    let suffix = '';
    if (onDisk.includes(v.version)) {
      suffix =
        v.version === activeVer
          ? ` · ${t('serviceDetail.suffixActive')}`
          : ` · ${t('serviceDetail.suffixInstalled')}`;
    }
    // #153: mark end-of-life and vulnerable PHP releases in the picker.
    if (id === 'php') suffix += phpSecuritySuffix(v.version, t);
    // The catalog labels every version with the service's name: "MariaDB 8.4.3" is a MySQL.
    return { value: v.version, label: `${id === 'mysql' ? `${nameForVersion(v.version)} ${v.version}` : v.label}${suffix}`, group };
  };
  // Merge catalog versions with manually-dropped (on-disk) version folders, so a
  // version added Laragon-style — download any build, drop it in
  // services/<id>/<version>/ — is listed and switchable even if it's not in the
  // catalog. The folder name is the version.
  const allVersions: { version: string; label: string; lts?: boolean }[] = [...svc.versions];
  for (const v of onDisk) {
    if (!allVersions.some((x) => x.version === v)) {
      allVersions.push({ version: v, label: `${nameForVersion(v)} ${v}` });
    }
  }
  const selectedIsLts = allVersions.some((v) => v.version === selected && v.lts);
  const displayName = selected ? nameForVersion(selected) : svc.name;

  // Python has no macOS catalog entry, so the dropdown read a bare "No versions"
  // with nothing to install and no reason given. Unlike Apache we deliberately keep
  // the row: EnvKit detects the system python3 (which macOS has) and puts it on
  // PATH, so the row is useful — it's the install path that needs explaining.
  // `allVersions` includes anything found on disk, so a manually-added build still
  // gets the normal UI — only take over when there is genuinely nothing to offer.
  const usesSystemPythonOnly =
    id === 'python' && envkit.platform !== 'win32' && allVersions.length === 0;
  // Apache has no macOS build yet (httpd comes from Apache Lounge, Windows-only).
  // The card used to be hidden entirely on mac, which read as a bug (#55/#70) —
  // now it's listed and this explains why it can't be installed. Same escape
  // hatch as Python: a manually-dropped build gets the normal UI.
  const apacheMacUnavailable =
    id === 'apache' && envkit.platform !== 'win32' && allVersions.length === 0;
  const memcachedMacUnavailable =
    id === 'memcached' && envkit.platform !== 'win32' && allVersions.length === 0;
  // Valkey and Typesense publish no Windows build at all; the card stays listed
  // (hiding it read as a bug for Apache on mac, #55/#70) and this says why. On
  // macOS the catalog lists neither on a Mac older than the build needs (Typesense: macOS 13).
  const macOnlyUnavailableKey =
    allVersions.length > 0
      ? null
      : id === 'valkey'
        ? envkit.platform === 'win32'
          ? 'serviceDetail.valkeyWinUnavailable'
          : envkit.platform === 'darwin'
            ? 'serviceDetail.valkeyMacTooOld'
            : null
        : id === 'typesense' && envkit.platform !== 'linux'
          ? envkit.platform === 'win32'
            ? 'serviceDetail.typesenseWinUnavailable'
            : 'serviceDetail.typesenseMacTooOld'
          : // SILO's macOS build needs macOS 13+; the catalog lists nothing below that.
            id === 'silo' && envkit.platform === 'darwin'
            ? 'serviceDetail.siloMacTooOld'
            : null;
  // Group the two engines so the switcher is clear.
  const mariaVersions = allVersions.filter((v) => isMariaVersion(v.version));
  const mysqlVersions = allVersions.filter((v) => !isMariaVersion(v.version));

  // One primary at a time: Install / Switch lead; the mailpit/minio openers are
  // primary only while neither of those is showing.
  const switchShown = Boolean(info?.installed && !info.active);
  // The system's package manager owns it (the new app on Linux: the distro's PHP-FPM, nginx,
  // MariaDB…): the engine refuses Update and Uninstall, so neither is offered.
  const systemPackages = svc?.systemPackages === true;
  const installActions: ActionBarItem[] = [];
  if (!info?.installed && carryKind === 'patch') {
    // The update dot's target: installed WITH the databases (never side by side on empty data).
    installActions.push({
      id: 'update',
      label: opBusy('update') ? t('serviceDetail.updatingLabel', { name: displayName }) : t('serviceDetail.dbCarryButton'),
      icon: 'refresh',
      variant: 'primary',
      priority: 100,
      busy: opBusy('update'),
      disabled: installing || !selected,
      adornment: !mysqlCarrySeen ? <NewDot title={t('nav.newFeature')} /> : undefined,
      onSelect: () => void updateMysqlKeepingData(),
    });
  } else if (!info?.installed) {
    if (!systemPackages) installActions.push({
      id: 'install',
      label: opBusy('install')
        ? t('serviceDetail.installingLabel', { name: displayName })
        : t('serviceDetail.install'),
      icon: 'download',
      variant: 'primary',
      priority: 100,
      busy: opBusy('install'),
      disabled: installing || !selected,
      onSelect: () =>
        void runInstall('install', t('serviceDetail.installLabel', { name: displayName }), () =>
          installVersion(selected),
        ),
    });
  } else {
    if (!info.active) {
      installActions.push({
        id: 'switch',
        label: t('serviceDetail.switchToVersion', { version: selected }),
        icon: 'play',
        variant: 'primary',
        priority: 100,
        busy: isStarting,
        disabled: installing,
        onSelect: () => void switchVersion(),
      });
    }
    // MySQL/MariaDB: a newer patch of the active line, already installed: the same confirm as the
    // not-installed one, then the carry. Else only while there is an update: the button used to be
    // here always and answered "Select a different version to update".
    const newest = svc.hasUpdate && !pgMinor && !onDisk.includes(svc.latestVersion ?? '') ? svc.latestVersion : undefined;
    if (!systemPackages && (carryKind === 'patch' || newest)) installActions.push({
      id: 'update',
      label: opBusy('update')
        ? t('serviceDetail.updatingLabel', { name: displayName })
        : carryKind === 'patch'
          ? t('serviceDetail.update')
          : t('serviceDetail.pgUpdateButton', { version: newest }),
      icon: 'refresh',
      priority: 50,
      busy: opBusy('update'),
      disabled: installing,
      adornment: carryKind === 'patch' && !mysqlCarrySeen ? <NewDot title={t('nav.newFeature')} /> : undefined,
      onSelect: () => {
        if (carryKind === 'patch') {
          void updateMysqlKeepingData();
          return;
        }
        if (!newest) return;
        picked.current = true;
        setSelected(newest);
        // Versions that live side by side (a database engine's data, PHP's sites) are not replaced:
        // the row now offers the new one, and says what happens to the active one.
        if (keepsActiveOnInstall || id === 'php') return;
        void runInstall('update', t('serviceDetail.updateLabel', { name: displayName }), () => envkit.services.update(id, newest));
      },
    });
    // Uninstall removes the SELECTED version only (other installed versions
    // stay). It used to be gated on `info.active`, which hid it whenever an idle
    // version was selected — so a user wanting to drop an idle version had to
    // select the active one instead, and that wiped every version
    // (envkit-releases #92, #93). This branch already guarantees the selected
    // version is installed.
    if (!systemPackages) installActions.push({
      id: 'uninstall',
      label: t('serviceDetail.uninstall'),
      icon: 'clear',
      priority: 10,
      busy: opBusy('uninstall'),
      disabled: installing,
      onSelect: () => void uninstallVersion(selected, `uninstall-${id}`),
    });
  }
  if (pgMinor) {
    installActions.push({
      id: 'pg-update',
      label: t('serviceDetail.pgUpdateButton', { version: pgMinor }),
      icon: 'refresh',
      variant: switchShown ? 'ghost' : 'primary',
      priority: 96,
      busy: isBusy(`pg-minor-${id}`),
      disabled: installing,
      adornment: !pgMajor && !pgUpgradeSeen ? <NewDot title={t('nav.newFeature')} /> : undefined,
      onSelect: () => void pgMove('minor', pgMinor),
    });
  }
  if (pgMajor) {
    installActions.push({
      id: 'pg-upgrade',
      label: t('serviceDetail.pgUpgradeButton', { major: pgMajor.split('.')[0] }),
      icon: 'refresh',
      priority: 95,
      busy: isBusy(`pg-major-${id}`),
      disabled: installing,
      adornment: !pgUpgradeSeen ? <NewDot title={t('nav.newFeature')} /> : undefined,
      onSelect: () => void pgMove('major', pgMajor),
    });
  }
  if (installing) {
    installActions.push({
      id: 'stop-install',
      label: t('serviceDetail.stopInstall'),
      icon: 'stop',
      variant: 'danger',
      priority: 90,
      onSelect: () =>
        void runAction({
          key: `cancel-install-${id}`,
          successToast: false,
          run: () => envkit.services.cancelInstall(id),
        }),
    });
  }
  if (info?.installed && info.path) {
    const path = info.path;
    installActions.push({
      id: 'open-folder',
      label: t('serviceDetail.openFolder'),
      icon: 'folder',
      priority: 20,
      onSelect: () =>
        void runAction({
          key: `open-svc-folder-${id}`,
          successToast: false,
          run: () => envkit.settings.openPath(path),
        }),
    });
  }
  if (id === 'mailpit' && svc.installed) {
    installActions.push({
      id: 'open-inbox',
      label: t('serviceDetail.openInbox'),
      icon: 'external',
      variant: switchShown ? 'ghost' : 'primary',
      priority: 60,
      onSelect: () =>
        void runAction({
          key: 'open-mailpit-inbox',
          successToast: false,
          run: () => envkit.shell.openExternal(`http://127.0.0.1:${mailpitPorts(config).ui}`),
        }),
    });
  }
  if (id === 'minio' && svc.installed) {
    installActions.push({
      id: 'open-console',
      label: t('serviceDetail.openConsole'),
      icon: 'external',
      variant: switchShown ? 'ghost' : 'primary',
      priority: 60,
      onSelect: () =>
        void runAction({
          key: 'open-minio-console',
          successToast: false,
          run: async () => {
            const d = await envkit.minio.getSettings();
            await envkit.shell.openExternal(`http://127.0.0.1:${d.consolePort}`);
          },
        }),
    });
  }
  if (id === 'silo' && svc.installed) {
    installActions.push({
      id: 'open-console',
      label: t('serviceDetail.openConsole'),
      icon: 'external',
      variant: switchShown ? 'ghost' : 'primary',
      priority: 60,
      onSelect: () =>
        void runAction({
          key: 'open-silo-console',
          successToast: false,
          run: async () => {
            // Only a version folder on disk (not recorded yet): no settings to read.
            const { settings } = await loadSiloSettings(envkit.silo);
            if (!settings) {
              toast.info(t('svcForms.silo.notInstalled'));
              return;
            }
            await envkit.shell.openExternal(`http://127.0.0.1:${settings.consolePort}`);
          },
        }),
    });
  }
  if (id === 'rustfs' && svc.installed) {
    installActions.push({
      id: 'open-console',
      label: t('serviceDetail.openConsole'),
      icon: 'external',
      variant: switchShown ? 'ghost' : 'primary',
      priority: 60,
      onSelect: () =>
        void runAction({
          key: 'open-rustfs-console',
          successToast: false,
          run: async () => {
            const d = await envkit.rustfs.getSettings();
            await envkit.shell.openExternal(d.consoleUrl);
          },
        }),
    });
  }

  // ----- header (hero) controls act on the ACTIVE version; picking and
  // switching versions lives on the Versions tab.
  const running = rt.state === 'running';
  const heroRun = (verb: 'start' | 'stop' | 'restart') =>
    runtime &&
    runAction({
      key: `${id}-hero-${verb}`,
      portShownOnPage: true,
      label:
        verb === 'start'
          ? t('serviceDetail.startLabel', { name: nameForVersion(activeVer) })
          : verb === 'stop'
            ? t('serviceDetail.stopLabel', { name: nameForVersion(activeVer) })
            : t('serviceDetail.restartLabel', { name: nameForVersion(activeVer) }),
      run: async () => {
        try {
          // Never stop + start: only the engine's restart asks the config check before it stops.
          await envkit.service[verb](runtime);
          clearRowError(id);
        } catch (err) {
          if (verb !== 'stop') setRowError(id, prettifyError(err));
          throw err;
        } finally {
          await refresh();
        }
      },
    });
  // A tab's forms are unmounted when it is left: ask before unsaved edits go, as on the site page.
  const selectTab = async (next: typeof tab) => {
    if (next !== tab && !(await mayLeaveForms(confirm, t))) return;
    setTab(next);
  };
  const openLog = () =>
    runAction({
      key: `log-${id}`,
      successToast: false,
      run: async () => {
        const ok = await openServiceLog(id);
        if (!ok) toast.info(t('serviceDetail.noLogYet'));
      },
    });
  const failure = errText ?? (rt.state === 'error' && rt.message ? tEngine(rt.message) : null);
  const explainFailure = () => {
    if (!runtime || !failure) return;
    explainNew.markSeen();
    void aiAnswer.ask(() => envkit.service.explain(runtime, failure));
  };
  // The engine's AutoRun message names the registry key; offer the fix on it.
  const autoRunBroken = mentionsCmdAutoRun(`${errText ?? ''}\n${rt.message ?? ''}`);
  const portText = running ? formatServicePort(rt.port) : null;
  const selectedWeb = coerceWebServer(config?.general?.web_server);
  const isActiveWeb = id === selectedWeb;
  // Another web server serves the sites and this one isn't turned on next to it: the engine
  // refuses to start it, so Start is off and says where to switch (as on Services).
  const webLocked =
    isWebServerId(id) &&
    !isActiveWeb &&
    !running &&
    Boolean(bundledById(status, selectedWeb)?.installed) &&
    !(status?.extraWebServers ?? []).some((e) => e.id === id);
  // Said under the header, not only as the greyed button's tooltip.
  const lockReason = startLocked
    ? t('svcForms.minio.replacedBySilo')
    : webLocked
      ? t('services.status.webLocked', { selected: webServerLabel(selectedWeb) })
      : null;
  const unavailable =
    usesSystemPythonOnly || apacheMacUnavailable || memcachedMacUnavailable || macOnlyUnavailableKey !== null;
  const installedAny = headerInstalled || onDisk.length > 0;
  const showTabs = installedAny && !unavailable;
  const missingSystemPackage = !unavailable && needsSystemPackage(svc, installedAny);
  const opener = installActions.find((a) => a.id === 'open-inbox' || a.id === 'open-console');

  const versionSelect = (
    <Dropdown
      controlSize="sm"
      className="w-56 max-w-full"
      ariaLabel={t('serviceDetail.versionPicker')}
      value={selected}
      disabled={installing}
      onChange={(v) => {
        picked.current = true;
        setSelected(v);
      }}
      placeholder={allVersions.length === 0 ? t('serviceDetail.noVersions') : selected || undefined}
      options={
        id === 'mysql'
          ? [
              ...mariaVersions.map((v) => versionOption(v, 'MariaDB')),
              ...mysqlVersions.map((v) => versionOption(v, 'MySQL')),
            ]
          : allVersions.map((v) => versionOption(v))
      }
    />
  );

  const progressBar = progress && (
    <div className="flex flex-col gap-1.5">
      <div className="h-1.5 overflow-hidden rounded-full bg-surface-raised">
        <div
          className="h-full origin-left rounded-full bg-primary transition-transform duration-300 rtl:origin-right"
          style={{ transform: `scaleX(${Math.min(100, Math.max(0, progress.percent)) / 100})` }}
        />
      </div>
      <p className="text-xs text-text-secondary">{progress.message}</p>
    </div>
  );

  // An extra MySQL/MariaDB version's start failure, on its own row. A broken
  // cmd AutoRun gets the same Fix (confirm + .reg backup) as the main server.
  const mysqlVersionFailure = (ver: string) => {
    const key = mysqlVersionErrorKey(ver);
    const msg = rowErrors.get(key);
    if (!msg) return undefined;
    return (
      <Callout
        tone="danger"
        role="alert"
        className="px-3 py-2"
        actions={
          mentionsCmdAutoRun(msg) && (
            <Button size="sm" variant="primary" busy={isBusy(`${id}-autorun`)} onClick={() => void runFixCmdAutoRun(key)}>
              {!isBusy(`${id}-autorun`) && <Icon name="optimize" size={14} />}
              {t('serviceDetail.autoRunFix')}
            </Button>
          )
        }
      >
        <p className="whitespace-pre-line">{msg}</p>
      </Callout>
    );
  };

  const versionRows = (
    rows: string[],
    render: (ver: string) => { label: string; tag?: string; vrt: typeof rt; meta?: React.ReactNode; actions?: React.ReactNode; busyKey: string; onRun: (verb: 'Start' | 'Stop') => void; failure?: React.ReactNode },
  ) => (
    <ul className="flex flex-col divide-y divide-border/60 overflow-hidden rounded-lg ring-1 ring-inset ring-border">
      {rows.map((ver) => {
        const r = render(ver);
        const on = r.vrt.state === 'running';
        const b = badgeForRuntime(r.vrt, t);
        return (
          <li key={ver} className="flex min-w-0 flex-wrap items-center gap-3 bg-background/30 px-3 py-2.5">
            <span dir="ltr" className="min-w-0 truncate font-mono text-sm text-foreground">{r.label}</span>
            {r.tag && <Badge tone="primary">{r.tag}</Badge>}
            <StatusPill state={b.state}>{b.label}</StatusPill>
            {r.meta}
            <div className="ms-auto flex shrink-0 items-center gap-1">
              {r.actions}
              <IconButton size="sm" tone="primary" label={t('serviceDetail.start')} disabled={on || isBusy(`${r.busyKey}-Start`)} onClick={() => r.onRun('Start')}>
                <Icon name="play" />
              </IconButton>
              <IconButton size="sm" tone="danger" label={t('serviceDetail.stop')} disabled={!on || isBusy(`${r.busyKey}-Stop`)} onClick={() => r.onRun('Stop')}>
                <Icon name="stop" />
              </IconButton>
            </div>
            {r.failure && <div className="basis-full">{r.failure}</div>}
          </li>
        );
      })}
    </ul>
  );

  // Not installed, the header already offers the version + Install; the body
  // keeps only the other ways in (custom version, a manual drop-in).
  const versionsPanel = (withInstallRow: boolean) => (
    <div className="flex flex-col gap-6">
      {withInstallRow && (
      <div className="flex flex-col gap-3">
        <h3 className="text-sm font-semibold text-foreground">{t('serviceDetail.installVersions')}</h3>
        <div className="flex flex-wrap items-center gap-3">
          <div className="flex shrink-0 items-center gap-2">
            {versionSelect}
            {selectedIsLts && <Badge tone="success">{t('serviceDetail.lts')}</Badge>}
          </div>
          <ActionBar label={t('serviceDetail.installVersions')} items={installActions} />
        </div>
        {dbVersionNote && <Hint className="text-xs">{dbVersionNote}</Hint>}
        {systemPackages && info?.installed && <Hint className="text-xs">{t('serviceDetail.systemPackagesHint')}</Hint>}
      </div>
      )}

      {phpVersions.length > 0 && (
        <div className="flex flex-col gap-3">
          <h3 className="text-sm font-semibold text-foreground">{t('serviceDetail.phpVersionsTitle')}</h3>
          {svc.noDefault && (
            <Callout tone="warning" className="px-3 py-2">
              {t('serviceDetail.phpNoDefault')}
            </Callout>
          )}
          {versionRows(phpVersions, (ver) => {
            const isDefault = ver === activeVer;
            const vrt = isDefault ? rt : phpVersionStatus(status, ver);
            const sites = sitesOnVersion(ver);
            const sitesShown = sitesOnPhp(status?.sites ?? [], ver, isDefault).length;
            const firstNonDefault = phpVersions.find((v) => v !== activeVer) === ver;
            return {
              label: `PHP ${ver}`,
              tag: isDefault ? t('serviceDetail.phpVersionDefault') : undefined,
              vrt,
              actions: isDefault || phpDefaultFixed ? undefined : (
                <span className="flex items-center gap-1.5">
                  {firstNonDefault && !phpMakeDefaultSeen && <NewDot title={t('nav.newFeature')} />}
                  <Button
                    size="sm"
                    variant="ghost"
                    busy={isBusy(`php-default-${ver}`)}
                    disabled={installing || isBusy(`php-default-${ver}`)}
                    onClick={() => void setPhpDefault(ver)}
                  >
                    {t('phpDefault.makeDefault')}
                  </Button>
                </span>
              ),
              busyKey: `php-ver-${ver}`,
              onRun: (verb) => runPhpVersion(ver, verb),
              failure: (
                <PhpSecurityNote
                  version={ver}
                  catalog={svc.versions.map((x) => x.version)}
                  installed={phpVersions}
                  isDefault={isDefault}
                  sites={sites}
                  onUpdate={(to) => void updatePhpPatch(ver, to)}
                  onMoveSites={(to) => void movePhpSites(ver, to)}
                  onMakeDefault={phpDefaultFixed ? undefined : (to) => void makePhpDefault(ver, to)}
                  onRemove={installing || systemPackages ? undefined : () => void uninstallVersion(ver, `php-remove-${ver}`)}
                  busy={isBusy(`php-update-${ver}`) || isBusy(`php-remove-${ver}`)}
                />
              ),
              meta: (
                <span className="flex min-w-0 items-center gap-2 text-xs text-text-muted">
                  {vrt.state === 'running' && vrt.port && <PortChips port={`:${vrt.port}`} />}
                  <span className="shrink-0">{t('serviceDetail.phpVersionSites', { count: sitesShown })}</span>
                  {vrt.state !== 'running' && !isDefault && sitesShown > 0 && (
                    <span className="truncate text-warning">{t('serviceDetail.phpVersionStoppedInUse')}</span>
                  )}
                </span>
              ),
            };
          })}
          <Hint className="text-xs">{t('serviceDetail.phpVersionsHint')}</Hint>
        </div>
      )}
      {/* Also without a version: the saved commands stay, and can be removed. */}
      {id === 'php' && <PhpCommands versions={phpVersions} />}

      {mysqlRunVersions.length > 0 && (
        <div className="flex flex-col gap-3">
          <h3 className="text-sm font-semibold text-foreground">{t('serviceDetail.mysqlVersionsTitle')}</h3>
          {versionRows(mysqlRunVersions, (ver) => {
            const isActive = ver === activeVer;
            const vrt = isActive ? rt : runtimeStatus(status, `mysql-${ver}`);
            const port = isActive
              ? (mysqlCfg?.port ?? 3306)
              : (mysqlCfg?.instances?.[ver]?.port ?? (vrt.port ? Number(vrt.port) : undefined));
            return {
              label: `${mysqlEngineName(ver)} ${ver}`,
              tag: isActive ? t('serviceDetail.mysqlVersionActive') : undefined,
              vrt,
              busyKey: `mysql-ver-${ver}`,
              onRun: (verb) => runMysqlVersion(ver, verb),
              failure: isActive ? undefined : mysqlVersionFailure(ver),
              meta: port !== undefined && (
                <span dir="ltr" className="select-text font-mono text-xs text-text-muted">DB_PORT={port}</span>
              ),
            };
          })}
          <Hint className="text-xs">{t('serviceDetail.mysqlVersionsHint')}</Hint>
        </div>
      )}

      {(svc.typedVersions || (CUSTOM_VERSION_SERVICES.has(id) && envkit.platform === 'win32' && settingAvailable('custom_version'))) && (
        <div className="flex flex-col gap-2">
          <h3 className="flex items-center gap-1.5 text-sm font-semibold text-foreground">
            {t('serviceDetail.customVersionLabel')}
            {svc.typedVersions && !typedVersionSeen && <NewDot title={t('nav.newFeature')} />}
          </h3>
          <div className="flex items-center gap-2">
            <Input
              controlSize="sm"
              value={customVersion}
              disabled={installing}
              onChange={(e) => setCustomVersion(e.target.value)}
              placeholder={CUSTOM_VERSION_EXAMPLE[id] ?? '1.2.3'}
              className="w-40 shrink-0"
            />
            <Button
              size="sm"
              className="shrink-0"
              busy={opBusy('custom')}
              disabled={installing || !customVersion.trim()}
              onClick={() => {
                if (svc.typedVersions) markTypedVersionSeen();
                runInstall('custom', t('serviceDetail.installLabel', { name: nameForVersion(customVersion.trim()) }), () =>
                  installVersion(customVersion.trim()),
                );
              }}
            >
              {t('serviceDetail.customVersionInstall')}
            </Button>
          </div>
          <Hint className="text-xs">
            {t(svc.typedVersions ? 'serviceDetail.customVersionHintUpstream' : 'serviceDetail.customVersionHint', { name: svc.name, example: CUSTOM_VERSION_EXAMPLE[id] ?? '1.2.3' })}
          </Hint>
        </div>
      )}

      <details className="group rounded-lg bg-background/30 px-3 py-2 ring-1 ring-inset ring-border">
        <summary className="flex cursor-pointer list-none items-center gap-2 text-xs font-medium text-text-secondary hover:text-foreground">
          <Icon name="chevronRight" size={12} className="transition-transform group-open:rotate-90 rtl:rotate-180 rtl:group-open:rotate-90" aria-hidden />
          {t('serviceDetail.addManually')}
        </summary>
        <Hint className="mt-2 text-xs">
          {t('serviceDetail.manualVersionHint', {
            dir: status?.dataDir ? `${status.dataDir}\\services\\${id}` : `…\\services\\${id}`,
          })}
        </Hint>
      </details>
    </div>
  );

  const settingsBody = nodeOnWindows ? (
    <NodeSettings />
  ) : builtIn ? (
    <FtpSettings />
  ) : !info?.installed ? (
    <Empty>{t('serviceDetail.installToEdit')}</Empty>
  ) : id === 'php' ? (
    <PhpSettings version={selected} />
  ) : id === 'mysql' ? (
    <MysqlSettings version={selected} active={!selected || selected === activeVer} />
  ) : id === 'nginx' ? (
    <NginxSettings version={selected} />
  ) : id === 'phpmyadmin' ? (
    <PmaSettings version={selected} />
  ) : id === 'adminer' ? (
    <AdminerSettings
      hostname={(config?.services?.adminer as { hostname?: string } | undefined)?.hostname || 'adminer.test'}
      mysqlPort={(config?.services?.mysql as { port?: number } | undefined)?.port ?? 3306}
      pgPort={(config?.services?.postgres as { port?: number } | undefined)?.port ?? 5432}
    />
  ) : id === 'go' || id === 'bun' || id === 'deno' || id === 'rust' || id === 'java' ? (
    <RuntimeToolSettings id={id} />
  ) : id === 'redis' ? (
    <RedisSettings />
  ) : id === 'memcached' ? (
    <MemcachedSettings />
  ) : id === 'minio' ? (
    <MinioSettings />
  ) : id === 'silo' ? (
    <MinioSettings server="silo" />
  ) : id === 'mercure' ? (
    <MercureSettings />
  ) : id === 'valkey' ? (
    <ValkeySettings />
  ) : id === 'typesense' ? (
    <TypesenseSettings />
  ) : id === 'rustfs' ? (
    <RustfsSettings />
  ) : id === 'opensearch' ? (
    <OpensearchSettings />
  ) : id === 'rabbitmq' ? (
    <RabbitmqSettings />
  ) : id === 'tomcat' ? (
    <TomcatSettings />
  ) : id === 'frankenphp' ? (
    <FrankenphpSettings />
  ) : id === 'postgres' ? (
    <>
      <PostgresConfCard />
      <PgvectorCard version={selected} />
    </>
  ) : id === 'nodejs' ? (
    <PackageManagers />
  ) : CONNECT_SERVICES.has(id) ? null : (
    <p className="text-sm text-text-muted">{t('serviceDetail.noSettings', { name: svc.name })}</p>
  );

  // #155: the Settings tab edits ONE PHP version. Without a picker here it was
  // always the default unless the user changed the Versions tab's install
  // dropdown first, so extensions looked pinned to the default PHP.
  const phpSettingsPicker = id === 'php' && phpVersions.length > 1 && (
    <div className="flex flex-wrap items-center gap-2">
      <label htmlFor="php-settings-version" className="text-sm font-medium text-foreground">
        {t('serviceDetail.phpSettingsVersionLabel')}
      </label>
      <Dropdown
        id="php-settings-version"
        controlSize="sm"
        className="w-56"
        value={phpVersions.includes(selected) ? selected : ''}
        disabled={installing}
        placeholder={selected || '—'}
        onChange={async (v) => {
          if (v === selected || !(await mayLeaveForms(confirm, t))) return;
          markPhpSettingsVersionSeen();
          picked.current = true;
          setSelected(v);
        }}
        options={phpVersions.map((v) => ({
          value: v,
          label: v === activeVer ? `PHP ${v} · ${t('serviceDetail.phpVersionDefault')}` : `PHP ${v}`,
        }))}
      />
      {!phpSettingsVersionSeen && <NewDot title={t('nav.newFeature')} />}
    </div>
  );

  const settingsPanel = (
    <div className="flex flex-col gap-6" key={portMoves}>
      {phpSettingsPicker}
      {info?.installed && CONNECT_SERVICES.has(id) && <ConnectCard id={id} />}
      {!nodeOnWindows && info?.installed && idle.length === 0 && selected !== activeVer && (
        <p className="rounded-lg bg-warning/5 px-3 py-2 text-xs text-warning ring-1 ring-inset ring-warning/25">{versionLabel}</p>
      )}
      {settingsBody && info?.installed && CONNECT_SERVICES.has(id) ? (
        <div className="flex flex-col gap-3 border-t border-border/60 pt-5">
          <h3 className="text-sm font-semibold text-foreground">{t('serviceDetail.configuration')}</h3>
          {settingsBody}
        </div>
      ) : (
        settingsBody
      )}
    </div>
  );

  // The active version's name; before an install, the one that would be installed.
  const headerName = activeVer ? nameForVersion(activeVer) : displayName;

  return (
    <div className="flex flex-col gap-5">
      {id === 'mysql' && <MysqlCarryNotice />}
      {/* Header: what it is, whether it's up, and the actions that matter now. */}
      <EntityHeader
        back={{ to: '/services', label: t('nav.services') }}
        logo={<ServiceLogoTile id={id === 'mysql' ? mysqlLogoId(activeVer ?? (selected || undefined)) : id} size={52} title={headerName} />}
        title={headerName}
        status={
          (runtime && headerInstalled) || idle.length > 0 ? (
            <StatusPill state={badge.state}>{badge.label}</StatusPill>
          ) : (
            <StatusPill state={headerInstalled ? 'ready' : 'notSetUp'}>
              {headerInstalled ? t('serviceDetail.installed') : t('serviceDetail.notInstalled')}
            </StatusPill>
          )
        }
        subtitle={<p className="line-clamp-2">{tEngine(svc.description)}</p>}
        actions={
          <>
            {!headerInstalled && !unavailable && idle.length === 0 ? (
              <>
                {versionSelect}
                <Button
                  size="sm"
                  variant="primary"
                  busy={opBusy('install')}
                  disabled={installing || !selected}
                  onClick={() =>
                    void runInstall('install', t('serviceDetail.installLabel', { name: displayName }), () =>
                      envkit.services.install(id, selected),
                    )
                  }
                >
                  {!opBusy('install') && <Icon name="download" size={14} />}
                  {opBusy('install') ? t('serviceDetail.installingLabel', { name: displayName }) : t('serviceDetail.install')}
                </Button>
              </>
            ) : (
              <>
                {opener && (
                  <Button size="sm" variant={running || !runtime ? 'primary' : 'ghost'} onClick={opener.onSelect}>
                    <Icon name="external" size={14} />
                    {opener.label}
                  </Button>
                )}
                {/* A taken port: the card below has the ways out, and Start would only fail again. */}
                {runtime && headerInstalled && !(heldPort && !running) && (running ? (
                  <>
                    <Button size="sm" variant="ghost" busy={isBusy(`${id}-hero-restart`)} onClick={() => void heroRun('restart')}>
                      {!isBusy(`${id}-hero-restart`) && <Icon name="refresh" size={14} />}
                      {t('serviceDetail.restart')}
                    </Button>
                    <Button size="sm" variant="danger" busy={isBusy(`${id}-hero-stop`)} onClick={() => void heroRun('stop')}>
                      {!isBusy(`${id}-hero-stop`) && <Icon name="stop" size={14} />}
                      {t('serviceDetail.stop')}
                    </Button>
                  </>
                ) : (
                  <Button
                    size="sm"
                    variant="primary"
                    busy={isStarting || isBusy(`${id}-hero-start`)}
                    disabled={startLocked || webLocked}
                    aria-describedby={lockReason ? 'start-lock-reason' : undefined}
                    onClick={() => void heroRun('start')}
                  >
                    {!(isStarting || isBusy(`${id}-hero-start`)) && <Icon name="play" size={14} />}
                    {t('serviceDetail.start')}
                  </Button>
                ))}
                {runtime && headerInstalled && (
                  <IconButton size="sm" label={t('serviceDetail.openLog')} onClick={() => void openLog()}>
                    <Icon name="log" size={14} />
                  </IconButton>
                )}
                {activePath && (
                  <IconButton
                    busy={isBusy(`open-svc-folder-${id}`)}
                    size="sm"
                    label={t('serviceDetail.openFolder')}
                    onClick={() =>
                      void runAction({ key: `open-svc-folder-${id}`, successToast: false, run: () => envkit.settings.openPath(activePath) })
                    }
                  >
                    <Icon name="folder" size={14} />
                  </IconButton>
                )}
              </>
            )}
          </>
        }
        meta={
          headerInstalled
            ? [
                // One rule: beside a "Version" / "Port" label the value is bare, as on Databases;
                // the "v" and ":" prefixes belong to the compact card and chip form only.
                ...(headerVersion ? [{ key: 'version', label: t('databases.version'), value: headerVersion }] : []),
                ...(portText ? [{ key: 'port', label: t('serviceDetail.facts.port'), value: <PortChips port={portText} /> }] : []),
                ...(isActiveWeb && runtime
                  ? [{ key: 'sites', label: t('nav.sites'), value: String(status?.sites?.length ?? 0) }]
                  : []),
                ...(activePath
                  ? [{ key: 'path', label: t('serviceDetail.facts.location'), value: activePath, title: activePath, grow: true }]
                  : []),
              ]
            : undefined
        }
        footer={
          <>
            {lockReason && runtime && headerInstalled && (
              <Callout tone="info" flush className="px-5">
                <p id="start-lock-reason">{lockReason}</p>
              </Callout>
            )}
            {idle.length > 0 && (
              <Callout
                tone="info"
                flush
                className="px-5"
                actions={
                  // One version: switch to it. Several: the user picks, on the Versions tab. There
                  // the row has the same button.
                  tab !== 'versions' && <Button
                    size="sm"
                    variant="primary"
                    busy={isStarting || isBusy(`${id}-Start`)}
                    disabled={installing || (idle.length === 1 && !info?.installed)}
                    onClick={() => (idle.length === 1 && selected === idle[0] ? void switchVersion() : void selectTab('versions'))}
                  >
                    {idle.length === 1 && selected === idle[0]
                      ? t('serviceDetail.switchToVersion', { version: versionName(idle[0]) })
                      : t('serviceDetail.chooseVersion')}
                  </Button>
                }
              >
                <p>
                  {t('serviceDetail.noVersionActiveNote', { versions: versionNames(id, svc.name, idle) })}
                  {keepsActiveOnInstall && ` ${t('serviceDetail.ownDataNote')}`}
                </p>
              </Callout>
            )}
            {nvmNode && activeVer && nvmNode !== activeVer && (
              <Callout tone="info" flush className="px-5">
                <p>{t('serviceDetail.nodeNvmToo', { nvm: nvmNode, own: activeVer })}</p>
              </Callout>
            )}
            {portStep?.id === id && (
              <Callout tone="info" flush role="status" className="px-5">
                <p>{portStep.text}</p>
              </Callout>
            )}
            {failure && portStep?.id !== id && (
              <Callout
                tone="danger"
                flush
                role="alert"
                className="px-5"
                actions={
                  <>
                    {!heldPort && (
                      <Button size="sm" variant="ghost" onClick={() => void openLog()}>
                        <Icon name="log" size={14} />
                        {t('serviceDetail.openLog')}
                      </Button>
                    )}
                    {runtime && !heldPort && (
                      <Button size="sm" variant="ghost" busy={aiAnswer.busy} onClick={explainFailure} title={t('aiAgent.explainServiceHint')}>
                        <Icon name="sparkles" size={14} />
                        {t('aiAgent.explain')}
                        {!explainNew.seen && <NewDot title={t('nav.newFeature')} />}
                      </Button>
                    )}
                    {autoRunBroken && (
                      <Button size="sm" variant="primary" busy={isBusy(`${id}-autorun`)} onClick={() => void runFixCmdAutoRun(id)}>
                        {!isBusy(`${id}-autorun`) && <Icon name="optimize" size={14} />}
                        {t('serviceDetail.autoRunFix')}
                      </Button>
                    )}
                    {heldPort && (
                      <PortHeldActions
                        holder={holder}
                        busy={isBusy(`${id}-close-holder`) ? 'close' : isBusy(`${id}-other-port`) ? 'move' : isBusy(`${id}-hero-start`) ? 'retry' : null}
                        onClose={() => void runCloseHolder()}
                        onMove={() => void moveToOtherPort()}
                        onRetry={() => void heroRun('start')}
                        isNew={!otherPortSeen}
                      />
                    )}
                    {/* Repair can't free a port another program holds. */}
                    {runtime && !heldPort && (
                      <Button size="sm" variant="primary" busy={isBusy(`${id}-repair`)} onClick={() => void runRepair()}>
                        {!isBusy(`${id}-repair`) && <Icon name="optimize" size={14} />}
                        {t('serviceDetail.repair')}
                      </Button>
                    )}
                  </>
                }
              >
                {heldPort ? (
                  <p title={failure}>
                    <PortHeldText conflict={heldPort} holder={holder} />
                  </p>
                ) : (
                  <p className="whitespace-pre-line">{failure}</p>
                )}
              </Callout>
            )}

            {/* The one install progress bar, in every layout (not installed, Settings, Versions).
                The Versions tab's install row used to render a second copy of it, so any install
                or "Update to PHP x" started there showed two bars. */}
            {progress && <div className="border-t border-border/60 px-5 py-3">{progressBar}</div>}
          </>
        }
      />

      {id === 'frankenphp' && <Hint className="text-xs">{t('serviceDetail.frankenphpEmbeddedPhp')}</Hint>}

      {unavailable ? (
        <Section>
          <Hint className="text-sm">
            {t(
              macOnlyUnavailableKey ??
                (apacheMacUnavailable
                  ? 'serviceDetail.apacheMacUnavailable'
                  : memcachedMacUnavailable
                    ? 'serviceDetail.memcachedMacUnavailable'
                    : 'serviceDetail.systemPythonOnly'),
            )}
          </Hint>
        </Section>
      ) : builtIn ? (
        <Section>{settingsPanel}</Section>
      ) : missingSystemPackage ? (
        <Section>
          <Hint className="text-sm">{t('serviceDetail.systemPackagesMissing', { name: svc.name })}</Hint>
        </Section>
      ) : !showTabs ? (
        <Section>
          <p className="mb-5 text-sm text-text-secondary">{t('serviceDetail.notInstalledLead', { name: svc.name })}</p>
          {versionsPanel(false)}
          {nodeOnWindows && (
            <div className="mt-6">
              <NvmSection />
            </div>
          )}
        </Section>
      ) : (
        <Panel>
          <Tabs
            idPrefix={`svc-${id}`}
            className="px-3 pt-1"
            aria-label={svc.name}
            active={tab}
            onSelect={(next) => void selectTab(next)}
            tabs={[
              { id: 'settings', label: t('serviceDetail.settings') },
              { id: 'versions', label: t('serviceDetail.tabVersions') },
            ]}
          />
          <div key={tab} {...tabPanelProps(`svc-${id}`, tab)} className="p-5">
            {tab === 'settings' ? settingsPanel : versionsPanel(true)}
          </div>
        </Panel>
      )}
      {confirmDialog}
      <AiAnswerModal state={aiAnswer.state} onClose={aiAnswer.close} />
    </div>
  );
}
