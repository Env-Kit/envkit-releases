import { prettifyError } from '@/lib/pretty-error';
import { useEffect, useMemo, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { rememberSettingsTab } from '@/lib/settings-tab';
import { useNavigate } from 'react-router-dom';
import { Button, Callout } from '@/components/ui/primitives';
import type { ActionBarItem } from '@/components/ui/ActionBar';
import { HomeSites } from '@/components/dashboard/HomeSites';
import { ServiceTable, type ServiceTableHandlers } from '@/components/dashboard/ServiceTable';
import { StackHealth, type PathStage, type StackHealthModel, type ToolchainId } from '@/components/dashboard/StackHealth';
import { SleepSuggestion } from '@/components/dashboard/SleepSuggestion';
import { FirstSiteNudge, useFirstSiteNudge } from '@/components/dashboard/FirstSiteNudge';
import { useAction } from '@/lib/action';
import { QUIET_UNTIL_INSTALLED, RUNTIME_ROWS } from '@/lib/constants';
import { hiddenSet, visibleItems } from '@/lib/hidden-items';
import { buildServiceRows, pickHomeSites, runtimeLanes, sortServiceRows, stackHealth, type ServiceRowModel } from '@/lib/dashboard-model';
import { envkit } from '@/lib/envkit';
import { usePortHolder } from '@/lib/use-port-holder';
import { StartCard } from '@/components/dashboard/StartCard';
import { openServiceLog } from '@/lib/logs-helpers';
import { bundledById, runtimeStatus, useStore } from '@/lib/store';
import { mysqlEngineName, mysqlLogoId } from '@/lib/mysql-engine';
import { formatServicePort } from '@/lib/service-filters';
import { tEngine } from '@/lib/engine-i18n';
import { readRecentSites } from '@/lib/recent-sites';
import { useToast } from '@/lib/toast';
import { OPEN_ONBOARDING_EVENT } from '@/lib/onboarding-plan';
import { MysqlCarryNotice } from '@/components/MysqlCarryNotice';
import { configReplacesMinio } from '@/lib/silo';
import { coerceWebServer, isWebServerId } from '../../../shared/web-server';

/** Sites listed on the home page before "View all". */
const HOME_SITE_LIMIT = 6;

/** Row label — the mysql service names its INSTALLED engine (MariaDB vs MySQL, #98). */
function rowName(id: string, bundled?: { name?: string; installedVersion?: string }): string {
  if (id === 'mysql' && bundled?.installedVersion) return mysqlEngineName(bundled.installedVersion);
  return bundled?.name ?? id;
}

export function Dashboard() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const { runAction } = useAction();
  const toast = useToast();
  const {
    status,
    config,
    starting,
    rowErrors,
    globalError,
    setGlobalError,
    refresh,
    refreshLive,
    setRowError,
    clearRowError,
  } = useStore();

  const portConflict = status?.portConflict ?? null;
  const conflictHolder = usePortHolder(portConflict && !portConflict.ours ? portConflict.port : null, coerceWebServer(config?.general?.web_server));

  // "Stop it": kill the foreign process holding :80/:443, re-apply, refresh.
  const stopConflictingProcess = () =>
    runAction({
      key: 'stop-port-conflict',
      label: t('dashboard.conflict.stopLabel'),
      global: true,
      // The run shows its own outcome: a refusal ("EnvKit won't stop it") is not a success
      // (envkit-releases#245 got both a success and an error toast).
      successToast: false,
      run: async () => {
        // EnvKit's own leftover, or another program the button named.
        const foreign = conflictHolder?.exe && conflictHolder.closable && envkit.ports.close;
        const res = foreign
          ? await envkit.ports.close!(portConflict!.port, conflictHolder.exe!).then(() => ({ stopped: true, process: conflictHolder.app ?? undefined, error: undefined }))
          : await envkit.ports.stopConflict();
        if (res.stopped) {
          toast.success(t('dashboard.conflict.stopped', { process: res.process ?? t('dashboard.conflict.aProcess') }));
        } else if (res.error) {
          toast.error(t('dashboard.conflict.stopFailed', { error: res.error }));
        }
        await refresh();
        await refreshLive();
      },
    });

  // Refresh immediately on mount; the store polls live status globally (every
  // route), so the dashboard has no interval of its own.
  useEffect(() => {
    void refreshLive();
  }, [refreshLive]);

  const runServiceAction = (row: ServiceRowModel, verb: 'Start' | 'Stop') =>
    runAction({
      key: `${row.id}-${verb}`,
      label: `${verb === 'Start' ? t('common.start') : t('common.stop')} ${row.name}`,
      run: async () => {
        try {
          if (verb === 'Start') await envkit.service.start(row.runtime);
          else await envkit.service.stop(row.runtime);
          clearRowError(row.id);
        } catch (err) {
          if (verb === 'Start') setRowError(row.id, prettifyError(err));
          throw err;
        } finally {
          await refreshLive();
        }
      },
    });

  const openLog = (id: string) =>
    runAction({
      key: `log-${id}`,
      successToast: false,
      run: async () => {
        const ok = await openServiceLog(id);
        if (!ok) toast.info(t('dashboard.noLogYet'));
      },
    });

  // Stable handler identities so memo'd rows skip re-rendering on the 4s poll;
  // the ref always points at this render's closures.
  const latest = useRef({ runServiceAction, openLog, clearRowError });
  latest.current = { runServiceAction, openLog, clearRowError };
  const handlers = useMemo<ServiceTableHandlers>(
    () => ({
      onStart: (row) => void latest.current.runServiceAction(row, 'Start'),
      onStop: (row) => void latest.current.runServiceAction(row, 'Stop'),
      onOpenLog: (row) => void latest.current.openLog(row.id),
      onDismiss: (row) => latest.current.clearRowError(row.id),
    }),
    [],
  );

  // After "Switch to SILO" a stopped MinIO can't start, so it gets no row.
  const replacesMinio = configReplacesMinio(config);

  // Everything the page says is derived from the live snapshot in one pass,
  // recomputed only when the snapshot (or a row error) actually changes — the
  // store already skips identical 4s polls, so this is quiet at rest.
  const { rows, notInstalled, webId, healthModel } = useMemo(() => {
    const webId = coerceWebServer(config?.general?.web_server);
    const phpBuiltIn = webId === 'frankenphp';
    const { rows } = buildServiceRows(
      RUNTIME_ROWS.map((def) => {
        const bundled = bundledById(status, def.bundledId);
        const rt = runtimeStatus(status, def.runtime);
        return {
          id: def.bundledId,
          runtime: def.runtime,
          installed: Boolean(bundled?.installed),
          isWebServer: isWebServerId(def.bundledId),
          logoId: def.bundledId === 'mysql' ? mysqlLogoId(bundled?.installedVersion) : def.bundledId,
          name: rowName(def.bundledId, bundled),
          version: bundled?.installedVersion,
          runtimeState: rt.state,
          port: formatServicePort(rt.port),
          message: rt.state === 'error' ? tEngine(rt.message) : undefined,
        };
      }),
      { webId, starting, rowErrors, replacesMinio, extraWeb: status?.extraWebServers },
    );

    const stage = (id: string): PathStage | undefined => {
      const row = rows.find((r) => r.id === id);
      return row ? { name: row.name, state: row.state, port: row.port ?? undefined } : undefined;
    };
    const web = stage(webId);
    const php = phpBuiltIn ? undefined : stage('php');
    const lanes = runtimeLanes(status?.sites, { phpInstalled: Boolean(php) || phpBuiltIn });
    // PHP being down only breaks the stack when PHP sites exist (or no site
    // exists yet to say otherwise) — a Node-only stack isn't "broken" by it.
    const phpServes = (lanes.find((l) => l.kind === 'php')?.sites.length ?? 0) > 0 || !status?.sites?.length;
    const runtimes: Partial<Record<ToolchainId, string>> = {};
    for (const id of ['nodejs', 'bun', 'deno', 'go', 'rust', 'python'] as const) {
      const svc = bundledById(status, id);
      if (svc?.installed && svc.installedVersion) runtimes[id] = svc.installedVersion;
    }
    const failing = rows.filter((r) => r.state === 'error');
    const counted = rows.filter((r) => r.id !== 'ftp' || r.state !== 'stopped');
    const health = stackHealth({
      failing: failing.map((r) => r.name),
      web,
      php: phpServes ? php : undefined,
      // FTP comes with EnvKit: alone it is still "nothing installed", unless it runs.
      running: counted.filter((r) => r.state === 'running').length,
      installed: counted.length,
      runtimes: Object.keys(runtimes).map((id) => bundledById(status, id)?.name ?? id),
    });

    const actions: ActionBarItem[] = [];
    if (failing[0]) {
      const first = failing[0];
      actions.push(
        {
          id: 'fix-log',
          label: t('dashboard.openLog'),
          icon: 'log',
          priority: 10,
          onSelect: () => latest.current.openLog(first.id),
        },
        {
          id: 'fix-open',
          label: t('dashboard.health.openService', { name: first.name }),
          icon: 'settings',
          priority: 20,
          onSelect: () => navigate(`/services/${first.id}`),
        },
      );
    } else if (health.key === 'noWebServer') {
      actions.push({
        id: 'install-web',
        label: t('dashboard.health.installWeb'),
        icon: 'download',
        variant: 'primary',
        priority: 20,
        onSelect: () => navigate('/services'),
      });
    } else if (health.key === 'runtimesOnly') {
      // Not a problem to fix: Rust or Go need no web server, so no primary button.
      actions.push({
        id: 'install-web',
        label: t('dashboard.health.installWeb'),
        icon: 'download',
        priority: 20,
        onSelect: () => navigate('/services'),
      });
    } else if (health.key === 'nothingInstalled') {
      // Where "Skip for now" lands: the next step is the wizard's first question.
      actions.push({
        id: 'choose-tools',
        label: t('dashboard.health.chooseTools'),
        icon: 'download',
        variant: 'primary',
        priority: 20,
        onSelect: () => window.dispatchEvent(new Event(OPEN_ONBOARDING_EVENT)),
      });
    }

    const healthModel: StackHealthModel = {
      health,
      siteCount: status?.sites?.length ?? 0,
      tld: config?.general?.tld || 'test',
      httpsTrusted: status?.ssl?.trusted !== false,
      web,
      php,
      phpBuiltIn,
      lanes,
      runtimes,
      anyWebInstalled: RUNTIME_ROWS.some(
        (def) => isWebServerId(def.bundledId) && bundledById(status, def.bundledId)?.installed,
      ),
      actions,
      // The same services the headline counts, or it says "All running" above "Stopped: FTP".
      services: counted.map((r) => ({ id: r.id, name: r.name, state: r.state })),
    };
    const notInstalled = RUNTIME_ROWS.flatMap((def) => {
      const bundled = bundledById(status, def.bundledId);
      if (QUIET_UNTIL_INSTALLED.has(def.bundledId)) return [];
      return bundled && !bundled.installed ? [{ id: def.bundledId, name: rowName(def.bundledId, bundled) }] : [];
    });
    return { rows: sortServiceRows(rows), notInstalled, webId, healthModel };
  }, [status, config?.general?.web_server, config?.general?.tld, replacesMinio, starting, rowErrors, t, navigate]);

  // Hidden sites and services stay out of these lists; the health line and
  // its counts above still count every service.
  const hiddenSites = useMemo(() => hiddenSet(config?.general, 'sites'), [config?.general]);
  const hiddenServices = useMemo(() => hiddenSet(config?.general, 'services'), [config?.general]);
  const picked = useMemo(
    () => pickHomeSites(visibleItems(status?.sites ?? [], (s) => s.name, hiddenSites, false), HOME_SITE_LIMIT, readRecentSites()),
    [status?.sites, hiddenSites],
  );
  // FTP comes with EnvKit: before the first site it is only noise, unless it runs.
  const noSites = !status?.sites?.length;
  const ownRows = useMemo(() => (noSites ? rows.filter((r) => r.id !== 'ftp' || r.state !== 'stopped') : rows), [rows, noSites]);
  const listedRows = useMemo(() => visibleItems(ownRows, (r) => r.id, hiddenServices, false), [ownRows, hiddenServices]);
  // Nothing here yet: the start card is the whole page.
  const fresh = healthModel.health.key === 'nothingInstalled' && healthModel.siteCount === 0;
  const healthShown = useMemo(
    () => ({ ...healthModel, services: healthModel.services.filter((svc) => !svc.id || !hiddenServices.has(svc.id)) }),
    [healthModel, hiddenServices],
  );
  // While the stack card above asks for an install first ("Choose what to install", "Install a
  // web server"), that is the next step: the first-site card waits (one call to action).
  const firstSite = useFirstSiteNudge({
    paused: healthModel.health.key === 'nothingInstalled' || healthModel.health.key === 'noWebServer',
  });

  const homeSites = (
    <HomeSites
      shown={picked.shown}
      total={picked.total}
      canServe={rows.length > 0}
      allHidden={picked.total === 0 && !noSites}
    />
  );

  return (
    <div className="@container flex flex-col gap-5">
      {!noSites && homeSites}
      {fresh ? <StartCard /> : <StackHealth model={healthShown} />}

      {portConflict && healthModel.anyWebInstalled && (
        <Callout
          tone="warning"
          actions={
            // Only when it can: EnvKit's own leftover, or a program it may close.
            (portConflict.ours !== false || conflictHolder?.closable) && (
              <Button
                variant="danger"
                size="sm"
                onClick={stopConflictingProcess}
                title={t('dashboard.conflict.stopTitle', { process: conflictHolder?.app ?? portConflict.process })}
              >
                {t('dashboard.conflict.stop', { process: conflictHolder?.app ?? portConflict.process })}
              </Button>
            )
          }
        >
          <pre className="whitespace-pre-wrap font-sans">{portConflict.message}</pre>
        </Callout>
      )}

      <MysqlCarryNotice />

      {/* Each notice in its own card: the HTTPS one has a button that means only itself. */}
      {healthModel.health.key !== 'nothingInstalled' && (status?.warnings ?? []).map((warning) => (
        <Callout
          key={warning}
          tone="warning"
          actions={
            // The HTTPS warning names Settings → HTTPS: one click takes the user there.
            status?.ssl?.trusted === false && /^HTTPS is not trusted yet/.test(warning) ? (
              <Button
                size="sm"
                variant="outline"
                onClick={() => {
                  rememberSettingsTab('https');
                  navigate('/settings');
                }}
              >
                {t('siteDetail.ssl.openHttpsSettings')}
              </Button>
            ) : undefined
          }
        >
          <pre className="whitespace-pre-wrap font-sans">{tEngine(warning)}</pre>
        </Callout>
      ))}

      {globalError && (
        <Callout tone="danger" role="alert" onDismiss={() => setGlobalError(null)} dismissLabel={t('common.dismiss')}>
          <pre className="whitespace-pre-wrap font-sans">{globalError}</pre>
        </Callout>
      )}

      {firstSite && <FirstSiteNudge nudge={firstSite} />}
      <SleepSuggestion />

      {!fresh && <ServiceTable
        rows={listedRows}
        installedCount={ownRows.length}
        notInstalled={notInstalled}
        siteCount={status?.sites?.length ?? 0}
        webId={webId}
        handlers={handlers}
      />}
      {noSites && !fresh && homeSites}
    </div>
  );
}
