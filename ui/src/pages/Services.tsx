import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Skeleton } from '@/components/ui/Skeleton';
import { useTranslation } from 'react-i18next';
import { Link, useNavigate } from 'react-router-dom';
import type { EnvKitAPI } from '@shared/ipc';
import { Button, Empty, IconButton, NewDot, PANEL_CLASS, ProgressBar, SearchInput, StatusPill, type StatusState } from '@/components/ui/primitives';
import { ActionBar, type ActionBarItem } from '@/components/ui/ActionBar';
import { FilterMenu, FilterSummary, type FilterSection } from '@/components/ui/FilterMenu';
import { ServiceLogoTile } from '@/components/ServiceLogo';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { tEngine } from '@/lib/engine-i18n';
import { serviceDisplay } from '@/lib/mysql-engine';
import { useIdleVersions, versionNames } from '@/lib/idle-versions';
import { runtimeStatus, useStore } from '@/lib/store';
import { BUNDLED_RUNTIME } from '@/lib/constants';
import { adminUiNotServed } from '@/lib/admin-ui-served';
import { pgAdminAvailable } from '@/lib/platform-offers';
import { useToast } from '@/lib/toast';
import { SILO_FEATURE_ID, configReplacesMinio, minioStartLocked } from '@/lib/silo';
import { coerceWebServer, isWebServerId, webServerLabel } from '../../../shared/web-server';
import { SERVICE_CATEGORIES } from '../../../shared/service-categories';
import {
  DEFAULT_SERVICE_FILTERS,
  SERVICE_STATUS_FILTERS,
  filterCounts,
  filterServices,
  formatServicePort,
  isFiltering,
  loadServiceFilters,
  matchesServiceQuery,
  saveServiceFilters,
  type ServiceCategoryFilter,
  type ServiceFilters,
  type ServiceStatusFilter,
} from '@/lib/service-filters';
import { useServiceQuery } from '@/lib/use-service-query';
import { BROWSE_BUCKETS_FEATURE_ID, browseBucketsItem, canBrowseBuckets, useBrowseBuckets } from '@/lib/browse-buckets';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import { HiddenToggle } from '@/components/HiddenToggle';
import { hiddenCount, useHiddenItems, useShowHidden, visibleItems } from '@/lib/hidden-items';
import { cn } from '@/lib/utils';
import { useContextActions } from '@/lib/context-actions';
import { APACHE_MAC_FEATURE_ID, RUST_FEATURE_ID, useSeenAfterVisit, useSeenFeature } from '@/lib/seen-feature';
import { useStuck } from '@/lib/use-stuck';
import { useWhenVisible } from '@/lib/use-when-visible';
import type { AppConfig, BundledService } from '@/lib/types';
import { httpsUrl } from '@shared/site-url';
import { configHttpsPort, siteAuthority } from '@/lib/site-url';
import { copyText } from '@/lib/clipboard';

type ServicesPageExtras = Awaited<ReturnType<EnvKitAPI['services']['pageExtras']>>;
type ServicesBadges = Awaited<ReturnType<EnvKitAPI['services']['badges']>>;

let extrasCache: ServicesPageExtras | null = null;
let badgesCache: ServicesBadges | null = null;

const ROW_CARD =
  cn(PANEL_CLASS, 'group flex items-center gap-3 px-4 py-3.5 transition-colors hover:border-foreground/20 hover:bg-surface/60');

/** Responsive card grid: as many ~14rem columns as the pane fits. */
const CARD_GRID = 'grid grid-cols-[repeat(auto-fill,minmax(min(100%,14rem),1fr))] gap-3';

const SUBHEADING = 'text-sm font-semibold text-foreground';

/** A catalog version worth printing ("latest" and other channel names are not). */
function displayableVersion(v: string | null | undefined): string | null {
  return v && /^v?\d/.test(v) ? v : null;
}

interface ServiceCardData {
  id: string;
  /** Brand mark — the mysql service shows Oracle MySQL's for a MySQL 8 install. */
  logoId: string;
  name: string;
  description: string;
  version: string;
  installed: boolean;
  /** Installed versions while none is active ("MariaDB 11.8.10"), else ''. */
  idle: string;
  runtime?: string;
  running: boolean;
  /** Port while running (runtime status), already formatted (":80"). */
  port: string | null;
  /** Other versions of this service running side by side (isolated PHP, extra MySQL). */
  alsoRunning: string;
  alsoRunningCount: number;
  /** Newer catalog version, when one exists for an installed service. */
  update: string | null;
  /** Newest catalog version, shown on not-installed cards. */
  latest: string | null;
  /** Install progress 0–100 while a download/install runs, else null. */
  installPercent: number | null;
  busy: boolean;
  inactiveWeb: boolean;
  webLockedTitle?: string;
  /** Why Start is off for a stopped MinIO while SILO stands in for it. */
  minioLockedTitle?: string;
  pillLabel: string | null;
  pillState: StatusState;
  /** Web UI this service serves (phpMyAdmin) — renders an Open action (envkit-releases #89). */
  openUrl?: string;
  /** Runs before opening (e.g. re-enable a disabled phpMyAdmin vhost, #115). */
  prepareOpen?: () => Promise<unknown>;
}

/**
 * Services that are new in 0.33.0-beta.50 (remove after beta.52): their card
 * gets a "new" dot until the user has seen the Services page once. Only
 * services nobody had before — never MinIO, Redis or any existing card.
 */
const NEW_SERVICE_FEATURES: Readonly<Record<string, string>> = {
  valkey: 'feat-service-valkey',
  typesense: 'feat-service-typesense',
  mercure: 'feat-service-mercure',
  rustfs: 'feat-service-rustfs',
  // OpenSearch and RabbitMQ (#106, Windows only: envkitd doesn't list them elsewhere).
  opensearch: 'feat-service-opensearch',
  rabbitmq: 'feat-service-rabbitmq',
  // Same id SILO's own page marks seen (lib/silo.ts).
  silo: SILO_FEATURE_ID,
  // New in 0.33.0-beta.55 (remove after beta.57); Services → Rust marks it seen too.
  rust: RUST_FEATURE_ID,
  // Java (Eclipse Temurin JDK), new in the Rust app; Services → Java marks it seen too.
  java: 'feat-services-java',
  // Tomcat on EnvKit's Java; Services → Tomcat → Settings marks it seen too.
  tomcat: 'feat-services-tomcat',
  // The built-in FTP server (envkit-releases#71); Services → FTP marks it seen.
  ftp: 'feat-service-ftp',
  // Apache on macOS (new app): a Mac user never had it; Windows users did, so no dot there.
  ...(envkit.platform === 'darwin' ? { apache: APACHE_MAC_FEATURE_ID } : {}),
};

interface ServiceCardProps extends ServiceCardData {
  onToggle: (runtime: string, running: boolean, name: string) => void;
  onInstall: (id: string) => void;
  /** Hidden from the list (shown only while "Hidden (N)" is on): dimmed, menu offers Unhide. */
  hidden?: boolean;
  /** Hide (true) or unhide (false) this service; never stops or changes it. */
  onHide: (id: string, name: string, hide: boolean) => void;
}

const ServiceCard = memo(function ServiceCard({
  id,
  logoId,
  name,
  description,
  version,
  installed,
  idle,
  runtime,
  running,
  port,
  alsoRunning,
  alsoRunningCount,
  update,
  latest,
  installPercent,
  busy,
  inactiveWeb,
  webLockedTitle,
  minioLockedTitle,
  pillLabel,
  pillState,
  openUrl,
  prepareOpen,
  onToggle,
  onInstall,
  hidden = false,
  onHide,
}: ServiceCardProps) {
  const { t } = useTranslation();
  const installing = installPercent !== null;
  const newFeature = NEW_SERVICE_FEATURES[id];
  const marker = useSeenAfterVisit(newFeature ?? `service-${id}`, Boolean(newFeature));
  const isNew = Boolean(newFeature) && !marker.seen;
  const browseBuckets = useBrowseBuckets();
  const bucketsFeature = useSeenFeature(BROWSE_BUCKETS_FEATURE_ID);

  const actions: ActionBarItem[] = [];
  if (!installing) {
    if (!installed) {
      actions.push({
        id: 'install',
        label: idle ? t('serviceDetail.chooseVersion') : t('services.install'),
        icon: idle ? undefined : 'download',
        variant: 'ghost',
        priority: 10,
        onSelect: () => onInstall(id),
      });
    } else if (runtime) {
      actions.push({
        id: 'toggle',
        label: running ? t('common.stop') : t('common.start'),
        icon: running ? 'stop' : 'play',
        variant: running ? 'ghost' : 'outline',
        priority: 10,
        busy,
        disabled: inactiveWeb || Boolean(minioLockedTitle),
        hint: webLockedTitle ?? minioLockedTitle,
        onSelect: () => onToggle(runtime, running, name),
      });
    }
    if (openUrl) {
      actions.push({
        id: 'open',
        label: t('adminUi.open'),
        icon: 'external',
        variant: 'ghost',
        onSelect: () =>
          void (prepareOpen ? prepareOpen() : Promise.resolve())
            .catch(() => undefined)
            .then(() => envkit.shell.openExternal(openUrl)),
      });
    }
    if (installed && canBrowseBuckets(id)) {
      actions.push(
        browseBucketsItem({
          label: t('files.store.browseBuckets'),
          dot: bucketsFeature.seen ? null : <NewDot title={t('nav.newFeature')} />,
          markSeen: bucketsFeature.markSeen,
          browse: () => void browseBuckets(id),
        }),
      );
    }
  }

  const hideItem = {
    id: 'hide',
    label: hidden ? t('sites.hide.unhide') : t('sites.hide.hide'),
    icon: hidden ? ('eye' as const) : ('eyeOff' as const),
    onSelect: () => onHide(id, name, !hidden),
  };
  // Right-click on the card: its actions plus Hide/Unhide. Registered by the card
  // itself (after its children each render), so a folded ActionBar menu can't
  // replace the list with only its own items.
  const cardRef = useRef<HTMLLIElement>(null);
  useContextActions(cardRef, () => [
    ...actions.flatMap(({ id: actionId, label, icon, disabled, onSelect }) => (onSelect ? [{ id: actionId, label, icon, disabled, onSelect }] : [])),
    hideItem,
  ]);

  return (
    // Stretched link: the whole card navigates, but the actions are siblings of
    // the <Link> (not nested inside it) so no interactive control sits in another.
    <li
      ref={cardRef}
      className={cn(
        PANEL_CLASS,
        'group relative flex min-w-0 flex-col gap-3 p-3.5 transition-colors hover:border-foreground/20 hover:bg-surface/60',
        hidden && 'opacity-60',
      )}
      data-hidden={hidden ? '' : undefined}
    >
      <Link
        to={`/services/${id}`}
        aria-label={name}
        onClick={isNew ? marker.markSeen : undefined}
        className="absolute inset-0 rounded-xl focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
      />
      <div className="flex min-w-0 items-start gap-3">
        <ServiceLogoTile id={logoId} size={48} title={name} />
        <div className="min-w-0 flex-1">
          <div className="flex min-w-0 items-start gap-2">
            {/* The name keeps its width and the status wraps under it when both don't fit: Russian
                statuses ("Остановлен") cut the names to "Ap…", "To…" (1.0.12-test.1). */}
            <div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2">
              <h3 className="flex min-w-0 max-w-full items-center gap-1.5 text-sm font-semibold leading-6 text-foreground">
                <span className="truncate" title={name}>{name}</span>
                {isNew && <NewDot title={t('nav.newFeature')} />}
                {hidden && (
                  <span className="inline-flex shrink-0 text-text-muted" title={t('sites.hide.mark')}>
                    <Icon name="eyeOff" size={14} aria-hidden="true" />
                    <span className="sr-only">{t('sites.hide.mark')}</span>
                  </span>
                )}
              </h3>
              {pillLabel ? <StatusPill state={pillState} className="shrink-0">{pillLabel}</StatusPill> : null}
            </div>
            {/* Above the stretched link; right-clicking the card offers the same items. */}
            <OverflowMenu
              className="relative -my-1 -me-1.5 shrink-0"
              size="sm"
              label={t('services.moreActions', { name })}
              items={[hideItem]}
            />
          </div>
          {/* Two lines before the ellipsis: at 900 px one line cut most descriptions short. */}
          <p className="line-clamp-2 text-xs leading-4 text-text-secondary" title={description}>{description}</p>
        </div>
      </div>

      {installing ? (
        <div className="flex h-8 items-center">
          <ProgressBar percent={installPercent} className="h-1" />
        </div>
      ) : (
        <div className="flex h-8 min-w-0 items-center gap-2">
          <p className="flex min-w-0 shrink-[2] items-center gap-2 font-mono text-xs text-text-muted">
            {installed ? (
              <>
                {/* Left-to-right in every language: ":18080" must not turn into "18080:" in Arabic. */}
                {version ? <span dir="ltr" className="truncate text-text-secondary">v{version}</span> : null}
                {port ? <span dir="ltr" className="shrink-0">{port}</span> : null}
                {alsoRunningCount > 0 ? (
                  <span className="relative shrink-0" title={t('services.alsoRunning', { versions: alsoRunning })}>
                    <span aria-hidden="true">+{alsoRunningCount}</span>
                    <span className="sr-only">{t('services.alsoRunning', { versions: alsoRunning })}</span>
                  </span>
                ) : null}
                {update ? (
                  <span
                    className="relative inline-flex shrink-0 items-center gap-1 text-accent"
                    title={t('services.updateAvailable', { version: update })}
                  >
                    <Icon name="cloudDownload" size={12} aria-hidden="true" />
                    <span className="sr-only">{t('services.updateAvailable', { version: update })}</span>
                  </span>
                ) : null}
              </>
            ) : idle ? (
              <span dir="ltr" className="truncate text-text-secondary" title={idle}>{idle}</span>
            ) : latest ? (
              <span className="truncate font-sans">{t('services.latest', { version: latest })}</span>
            ) : null}
          </p>
          {actions.length > 0 ? (
            <ActionBar
              label={t('services.actionsAria', { name })}
              align="end"
              className="relative"
              items={actions}
            />
          ) : null}
        </div>
      )}
    </li>
  );
});

function ServicesExtras({
  bundled,
  onRefreshBadges,
}: {
  bundled: BundledService[];
  onRefreshBadges: () => Promise<void>;
}) {
  const [extrasRef, extrasVisible] = useWhenVisible<HTMLDivElement>();
  const [extras, setExtras] = useState<ServicesPageExtras | null>(extrasCache);

  const reloadExtras = useCallback(async () => {
    extrasCache = null;
    try {
      const data = await envkit.services.pageExtras();
      extrasCache = data;
      setExtras(data);
      await onRefreshBadges();
    } catch {
      // keep previous
    }
  }, [onRefreshBadges]);

  useEffect(() => {
    if (!extrasVisible) return;
    if (extrasCache) {
      setExtras(extrasCache);
      return;
    }
    let cancelled = false;
    void (async () => {
      try {
        const data = await envkit.services.pageExtras();
        extrasCache = data;
        if (!cancelled) setExtras(data);
      } catch {
        // sections stay hidden
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [extrasVisible]);

  return (
    <div ref={extrasRef} className="flex flex-col gap-5">
      {extras ? (
        <>
          <AdminUiSection adminUi={extras.adminUi} bundled={bundled} onReload={reloadExtras} />
          <DatabaseEnvSection connections={extras.connections} />
        </>
      ) : extrasVisible ? (
        <Skeleton className="h-8 rounded-lg" />
      ) : null}
    </div>
  );
}

export function Services() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const { runAction, isBusy } = useAction();
  const { status, config, refresh, refreshLive, starting, rowErrors, installProgress } = useStore();
  const bundled = status?.bundledServices ?? [];
  const selectedWeb = coerceWebServer(config?.general?.web_server);
  const selectedWebName = webServerLabel(selectedWeb);
  const replacesMinio = configReplacesMinio(config);
  const extraWeb = useMemo(() => new Set((status?.extraWebServers ?? []).map((e) => e.id as string)), [status?.extraWebServers]);

  const [badges, setBadges] = useState<ServicesBadges | null>(badgesCache);
  const [filters, setFilters] = useState<ServiceFilters>(loadServiceFilters);
  // Same text as the side list's search box, so one query filters both.
  const [query, setQuery] = useServiceQuery();
  const [stickyRef, stuck] = useStuck<HTMLDivElement>();
  useEffect(() => saveServiceFilters(filters), [filters]);

  useEffect(() => {
    if (badgesCache) {
      setBadges(badgesCache);
      return;
    }
    let cancelled = false;
    const load = async () => {
      try {
        const data = await envkit.services.badges();
        badgesCache = data;
        if (!cancelled) setBadges(data);
      } catch {
        // catalog badges remain
      }
    };
    const raf = requestAnimationFrame(() => {
      if (typeof requestIdleCallback === 'function') {
        requestIdleCallback(() => void load(), { timeout: 12_000 });
      } else {
        window.setTimeout(() => void load(), 3000);
      }
    });
    return () => {
      cancelled = true;
      cancelAnimationFrame(raf);
    };
  }, []);

  // An uninstalled active version leaves the others without an active one: not "Install".
  const idleVersions = useIdleVersions(status?.bundledServices);

  const nodeVersion =
    badges?.nvm?.installed && badges.nvm.current ? badges.nvm.current : null;
  const pythonSys = badges?.python ?? null;

  // Runtime facts per card from the shared store snapshot (the 4s live poll) —
  // no probes of our own.
  const runtimeFacts = useMemo(() => {
    const map = new Map<string, { running: boolean; error: boolean; port: string | null }>();
    for (const svc of bundled) {
      const runtime = BUNDLED_RUNTIME[svc.id] as string | undefined;
      if (runtime) {
        const rt = runtimeStatus(status, runtime);
        map.set(svc.id, {
          running: rt.state === 'running',
          error: rt.state === 'error',
          port: rt.state === 'running' ? formatServicePort(rt.port) : null,
        });
      }
    }
    return map;
  }, [bundled, status]);

  // Side-by-side versions that are running (isolated php-cgi per version, extra
  // MySQL/MariaDB servers, #105) — shown as "+N" on the PHP / MariaDB cards.
  const sideBySide = useMemo(() => {
    const php: string[] = [];
    const mysql: string[] = [];
    for (const s of status?.services ?? []) {
      if (s.state !== 'running' || !s.version) continue;
      if (s.kind === 'php-isolated') php.push(s.version);
      else if (s.kind === 'mysql-instance') mysql.push(s.version);
    }
    return { php, mysql } as Record<string, string[]>;
  }, [status?.services]);

  // phpMyAdmin is only reachable once it's enabled (the web server serves it at
  // this host); disabled means there's nothing to open.
  const pma = (config?.services as Record<string, { hostname?: string; enabled?: boolean }> | undefined)
    ?.['phpmyadmin'];
  // A disabled phpMyAdmin (a hand-edited config, or an older build) still gets
  // the button: opening re-enables the vhost first (#115).
  const httpsPort = configHttpsPort(config);
  const pmaHost = pma?.hostname || 'phpmyadmin.test';
  const adminer = (config?.services as Record<string, { hostname?: string; enabled?: boolean }> | undefined)
    ?.['adminer'];
  const adminerHost = adminer?.enabled === false ? '' : adminer?.hostname || 'adminer.test';

  const cards = useMemo((): ServiceCardData[] => {
    return bundled.map((svc: BundledService) => {
      const isNode = svc.id === 'nodejs' && envkit.platform === 'win32';
      const isPython = svc.id === 'python';
      const installed = isNode
        ? Boolean(nodeVersion) || svc.installed
        : isPython
          ? svc.installed || Boolean(pythonSys?.installed)
          : svc.installed;
      const version = isNode
        ? svc.installedVersion || (nodeVersion ?? '').replace(/^v/, '')
        : isPython
          ? svc.installedVersion || pythonSys?.version || ''
          : (svc.installedVersion ?? '');

      const runtime = BUNDLED_RUNTIME[svc.id] as string | undefined;
      const facts = runtimeFacts.get(svc.id);
      const running = facts?.running ?? false;
      const isWeb = isWebServerId(svc.id);
      // A web server that also runs on its own ports (#234) is a normal service, not locked.
      const inactiveWeb = isWeb && svc.id !== selectedWeb && !extraWeb.has(svc.id);
      const progress = installProgress[svc.id];
      const installPercent =
        progress && progress.phase !== 'done' && progress.phase !== 'error' ? progress.percent : null;
      const others = (sideBySide[svc.id] ?? []).filter((v) => v !== version);

      const idle = installed ? [] : (idleVersions[svc.id] ?? []);

      // Honest state, most urgent first. Not installed shows no pill — the
      // Install action already says it.
      const pill: { label: string | null; state: StatusState } =
        installPercent !== null
          ? { label: t('services.installing', { percent: Math.round(installPercent) }), state: 'starting' }
          : !installed
            ? { label: idle.length > 0 ? t('serviceDetail.noVersionActive') : null, state: 'notSetUp' }
            : inactiveWeb
              ? { label: t('services.status.inactive'), state: 'muted' }
              : starting.has(svc.id)
                ? { label: t('services.status.starting'), state: 'starting' }
                : runtime && (facts?.error || rowErrors.has(svc.id)) && !running
                  ? { label: t('services.status.failed'), state: 'error' }
                  : runtime && running
                    ? { label: t('services.status.running'), state: 'running' }
                    : runtime
                      ? { label: t('services.status.stopped'), state: 'stopped' }
                      : { label: t('services.status.ready'), state: 'ready' };

      // The mysql service is named after its INSTALLED engine (MySQL 8 vs MariaDB),
      // and its logo follows the same version, not the service id.
      const display = serviceDisplay(svc.id, svc.name, svc.id, installed ? version : idle[0]);
      return {
        id: svc.id,
        logoId: display.logoId,
        name: display.name,
        description: tEngine(svc.description),
        version,
        installed,
        idle: versionNames(svc.id, svc.name, idle),
        runtime,
        running,
        port: facts?.port ?? null,
        alsoRunning: others.join(', '),
        alsoRunningCount: others.length,
        update: installed && svc.hasUpdate && svc.latestVersion ? svc.latestVersion : null,
        latest: displayableVersion(svc.latestVersion ?? svc.versions?.[0]?.version),
        installPercent,
        busy: Boolean(runtime && (isBusy(`svc-${runtime}-start`) || isBusy(`svc-${runtime}-stop`))),
        inactiveWeb,
        webLockedTitle: inactiveWeb
          ? t('services.status.webLocked', { selected: selectedWebName })
          : undefined,
        minioLockedTitle: minioStartLocked(svc.id, replacesMinio, running)
          ? t('svcForms.minio.replacedBySilo')
          : undefined,
        pillLabel: pill.label,
        pillState: pill.state,
        // phpMyAdmin has no runtime of its own — it's served by the web server at
        // its own .test host, so the card gets an Open action instead of the
        // start/stop it can't have (envkit-releases #89).
        openUrl:
          svc.id === 'phpmyadmin' && installed && pmaHost
            ? httpsUrl(pmaHost, httpsPort)
            : svc.id === 'adminer' && installed && adminerHost
              ? httpsUrl(adminerHost, httpsPort)
              : undefined,
        // Every time, not only while it is off: turning it on again starts a stopped PHP, web
        // server and MySQL and warns about one that isn't installed (else the page was a 502).
        prepareOpen:
          svc.id === 'phpmyadmin' && installed
            ? () => envkit.adminUi.setPhpMyAdmin(true)
            : undefined,
      };
    });
  }, [adminerHost, bundled, extraWeb, httpsPort, idleVersions, installProgress, isBusy, nodeVersion, pmaHost, pythonSys, replacesMinio, rowErrors, runtimeFacts, selectedWeb, selectedWebName, sideBySide, starting, t]);

  // Hidden services are left out unless "Hidden (N)" is on; the filters,
  // counts and empty states below all work on that list.
  const hiddenItems = useHiddenItems(config?.general, envkit.settings.save, refresh);
  const hideFeature = useSeenFeature('feat-services-hide');
  const hiddenN = useMemo(() => hiddenCount(cards, (c) => c.id, hiddenItems.services), [cards, hiddenItems.services]);
  const [showHidden, setShowHidden] = useShowHidden('services', hiddenN);
  const listed = useMemo(
    () => visibleItems(cards, (c) => c.id, hiddenItems.services, showHidden),
    [cards, hiddenItems.services, showHidden],
  );
  const onHide = useCallback(
    (id: string, name: string, hide: boolean) => {
      hideFeature.markSeen();
      void runAction({
        key: `hide-service-${id}`,
        label: hide ? t('sites.hide.hide') : t('sites.hide.unhide'),
        successMessage: hide ? t('sites.hide.hidden', { name }) : t('sites.hide.shown', { name }),
        startToast: false,
        run: () => hiddenItems.setHidden('services', id, hide),
      });
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [hiddenItems.setHidden, runAction, t],
  );

  // Search narrows first, so the dropdown counts say what picking an option
  // shows for the current query.
  const searched = useMemo(
    () => listed.filter((c) => matchesServiceQuery([c.name, c.id, c.description], query, c.id)),
    [listed, query],
  );
  const visible = useMemo(() => filterServices(searched, filters), [searched, filters]);
  const counts = useMemo(() => filterCounts(searched, filters), [searched, filters]);
  const filtering = isFiltering(filters) || query.trim() !== '';

  // One shared filter control (components/ui/FilterMenu.tsx, also on Sites).
  const filterFeature = useSeenFeature('feat-filter-menu');
  const filterSections = useMemo<FilterSection[]>(
    () => [
      {
        id: 'status',
        label: t('filters.status'),
        value: filters.status,
        allValue: 'all',
        options: SERVICE_STATUS_FILTERS.map((s) => ({ value: s, label: t(`services.statusFilter.${s}`), count: counts.status[s] })),
        onChange: (v) => setFilters((f) => ({ ...f, status: v as ServiceStatusFilter })),
      },
      {
        id: 'category',
        label: t('filters.category'),
        value: filters.category,
        allValue: 'all',
        options: (['all', ...SERVICE_CATEGORIES] as const).map((c) => ({ value: c, label: t(`services.category.${c}`), count: counts.category[c] })),
        onChange: (v) => setFilters((f) => ({ ...f, category: v as ServiceCategoryFilter })),
      },
    ],
    [counts, filters, setFilters, t],
  );

  const refreshBadges = useCallback(async () => {
    badgesCache = null;
    try {
      const data = await envkit.services.badges();
      badgesCache = data;
      setBadges(data);
    } catch {
      // keep previous
    }
  }, []);

  const onToggle = useCallback(
    (runtime: string, running: boolean, name: string) => {
      void runAction({
        key: `svc-${runtime}-${running ? 'stop' : 'start'}`,
        label: `${running ? t('common.stop') : t('common.start')} ${name}`,
        run: async () => {
          if (running) await envkit.service.stop(runtime);
          else await envkit.service.start(runtime);
          await refreshLive();
        },
      });
    },
    [runAction, t, refreshLive],
  );

  // Install picks a version and checks platform availability on the detail page.
  const onInstall = useCallback((id: string) => navigate(`/services/${id}`), [navigate]);

  const clearFilters = () => {
    setFilters(DEFAULT_SERVICE_FILTERS);
    setQuery('');
  };

  return (
    <div className="flex flex-col gap-5">
      {/* Toolbar pinned while the grid scrolls (same sticky recipe as Sites).
          With the side list (@2xl), drop the start-edge bleed and the upward
          margin so the band stays in this column. The sticky offset stays
          negative at every width so the band pins flush to the pane. The fill
          is transparent until data-stuck (cards under the buttons). */}
      <div
        ref={stickyRef}
        data-stuck={stuck ? '' : undefined}
        className="app-sticky sticky -top-5 z-[var(--z-sticky)] -mx-4 -my-3 flex flex-nowrap items-center gap-2 px-4 py-3 sm:-top-6 sm:-mx-6 sm:px-6 @2xl:mt-0 @2xl:ms-0 @2xl:ps-0"
      >
        <Button
          size="sm"
          className="shrink-0"
          onClick={() =>
            runAction({
              key: 'catalog-refresh',
              label: t('services.refreshVersions'),
              run: async () => {
                await envkit.services.refresh();
                await refresh();
                extrasCache = null;
                await refreshBadges();
              },
            })
          }
          busy={isBusy('catalog-refresh')}
        >
          {!isBusy('catalog-refresh') && <Icon name="refresh" size={14} />}
          {t('services.refreshVersions')}
        </Button>
        <div className="ms-auto flex min-w-0 flex-1 flex-nowrap items-center justify-end gap-2">
          {/* The side list carries this box on wide panes; it only shows here
              when the list is hidden (same @2xl breakpoint as ServicesLayout).
              It gives way first so the filters stay on one row at 900 px. */}
          <SearchInput
            wrapperClassName="min-w-0 max-w-48 flex-1 @2xl:hidden"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t('services.nav.filter')}
            aria-label={t('services.nav.filter')}
          />
          {/* New in the Rust/Tauri build: hide/unhide services (card ⋯ menu or right-click). */}
          {hiddenN > 0 && !hideFeature.seen && <NewDot title={t('nav.newFeature')} />}
          <HiddenToggle
            className="shrink-0"
            count={hiddenN}
            on={showHidden}
            onChange={(on) => {
              hideFeature.markSeen();
              setShowHidden(on);
            }}
          />
          <FilterMenu
            sections={filterSections}
            newDot={filterFeature.seen ? undefined : t('nav.newFeature')}
            onOpen={filterFeature.markSeen}
          />
        </div>
      </div>

      {filtering && listed.length > 0 ? (
        <FilterSummary
          text={t('services.showing', { visible: visible.length, total: listed.length })}
          sections={filterSections}
          onClear={clearFilters}
          clearLabel={t('services.clearFilters')}
        />
      ) : null}

      {visible.length > 0 ? (
        <ul className={CARD_GRID} aria-label={t('nav.services')}>
          {visible.map((card) => (
            <ServiceCard
              key={card.id}
              {...card}
              onToggle={onToggle}
              onInstall={onInstall}
              hidden={hiddenItems.services.has(card.id)}
              onHide={onHide}
            />
          ))}
        </ul>
      ) : cards.length > 0 && listed.length === 0 ? (
        <Empty
          action={
            <Button size="sm" variant="outline" onClick={() => setShowHidden(true)}>
              {t('hidden.showButton')}
            </Button>
          }
        >
          {t('services.hiddenAll')}
        </Empty>
      ) : cards.length > 0 ? (
        <Empty
          action={
            <Button size="sm" variant="outline" onClick={clearFilters}>
              {t('services.showAll')}
            </Button>
          }
        >
          {t('services.emptyFiltered')}
        </Empty>
      ) : null}

      <ServicesExtras bundled={bundled} onRefreshBadges={refreshBadges} />
    </div>
  );
}

/** Connection details for installed DB engines, with a one-click copy as .env. */
const DatabaseEnvSection = memo(function DatabaseEnvSection({
  connections: conn,
}: {
  connections: ServicesPageExtras['connections'];
}) {
  const { t } = useTranslation();
  const toast = useToast();

  const rows = [
    conn.mysql && { key: 'mysql', label: 'MySQL / MariaDB', id: 'mysql', d: conn.mysql },
    conn.postgres && { key: 'postgres', label: 'PostgreSQL', id: 'postgres', d: conn.postgres },
    conn.mongodb && { key: 'mongodb', label: 'MongoDB', id: 'mongodb', d: null, uri: conn.mongodb.uri },
    conn.redis && { key: 'redis', label: 'Redis', id: 'redis', d: conn.redis },
  ].filter(Boolean) as Array<{
    key: string;
    label: string;
    id: string;
    d: { host: string; port: number; username: string; password: string } | null;
    uri?: string;
  }>;
  if (rows.length === 0) return null;

  const copy = async () => {
    if (await copyText(conn.env)) toast.success(t('dbEnv.copied'));
    else toast.error(t('dbEnv.copyFailed'), { reported: false });
  };

  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center justify-between gap-2">
        <h3 className={SUBHEADING}>
          {t('dbEnv.title')}
        </h3>
        <Button size="sm" variant="primary" onClick={() => void copy()}>
          {t('dbEnv.copyEnv')}
        </Button>
      </div>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        {rows.map((r) => (
          <div key={r.key} className={ROW_CARD}>
            <ServiceLogoTile id={r.id} size={48} title={r.label} />
            <div className="min-w-0 flex-1">
              <h4 className="truncate text-base font-semibold text-foreground">{r.label}</h4>
              {r.uri ? (
                <p className="mt-0.5 truncate font-mono text-xs text-text-secondary">
                  <bdi dir="ltr">{r.uri}</bdi>
                </p>
              ) : r.d ? (
                <p className="mt-0.5 truncate font-mono text-xs text-text-secondary">
                  {/* No user (Redis): no dangling "·". */}
                  <bdi dir="ltr">{r.d.username ? `${r.d.host}:${r.d.port} · ${r.d.username}` : `${r.d.host}:${r.d.port}`}</bdi>
                </p>
              ) : null}
            </div>
          </div>
        ))}
      </div>
    </div>
  );
});

type AdminUiRow = {
  key: string;
  /** Which admin UI's `envkit:adminui:progress` lines belong to this card. */
  progressKind: 'pgadmin' | 'mongoExpress';
  logoId: string;
  title: string;
  d: ServicesPageExtras['adminUi']['pgadmin'];
  set: (e: boolean) => Promise<unknown>;
};

const AdminUiCard = memo(function AdminUiCard({
  row,
  onReload,
}: {
  row: AdminUiRow;
  onReload: () => Promise<void>;
}) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { config, setConfig } = useStore();
  const busy = isBusy(`adminui-${row.key}`);
  const d = row.d;
  // Enabling runs download → one-time setup → start (often 20 s+): show each
  // step on the card instead of a silent "Off" that jumps to "Running".
  const [enabling, setEnabling] = useState(false);
  const [step, setStep] = useState<string | null>(null);
  // Subscribed for the card's lifetime: the first step can arrive before a
  // re-render would have attached an enabling-only listener.
  useEffect(
    () =>
      envkit.adminUi.onProgress((p) => {
        if (p.kind === row.progressKind) setStep(p.message);
      }),
    [row.progressKind],
  );

  const ui = row.progressKind === 'pgadmin' ? 'pgAdmin' : 'mongo-express';
  const notServed = Boolean(d?.enabled) && adminUiNotServed(ui.toLowerCase(), config?.general?.web_server);
  const pill: { label: string; state: StatusState } = enabling
    ? { label: t('adminUi.starting'), state: 'starting' }
    : !d?.enabled
    ? { label: t('adminUi.off'), state: 'muted' }
    : d.state === 'running'
      ? { label: t('adminUi.running'), state: 'running' }
      : d.state === 'starting'
        ? { label: t('adminUi.starting'), state: 'starting' }
        : { label: t('adminUi.stopped'), state: 'stopped' };

  const subtitle = enabling
    ? step ? tEngine(step) : t('adminUi.settingUp')
    : notServed
    ? t('adminUi.notOnApache', { ui })
    : d?.enabled
    ? d.state === 'starting'
      ? t('adminUi.startingHint')
      : t('adminUi.servedAt', { host: siteAuthority(d.hostname, config) })
    : d?.installed
      ? t('adminUi.installedEnableToRun')
      : t('adminUi.downloadsOnFirstEnable');

  const toggle = () => {
    if (!d) return;
    void runAction({
      key: `adminui-${row.key}`,
      label: d.enabled ? t('adminUi.disabling') : t('adminUi.settingUp'),
      global: true,
      run: async () => {
        const turningOn = !d.enabled;
        if (turningOn) {
          setStep(null);
          setEnabling(true);
        }
        try {
          await row.set(turningOn);
          // The Databases page reads the enabled flag from the store's config.
          setConfig((await envkit.config()) as AppConfig);
        } finally {
          setEnabling(false);
          setStep(null);
          await onReload();
        }
      },
    });
  };

  return (
    <div className={ROW_CARD}>
      <ServiceLogoTile id={row.logoId} size={48} title={row.title} />
      <div className="min-w-0 flex-1">
        <h4 className="truncate text-base font-semibold text-foreground">{row.title}</h4>
        <p className={cn('mt-0.5 text-xs text-text-secondary', !notServed && 'line-clamp-1')} aria-live="polite">{subtitle}</p>
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        <StatusPill state={pill.state} className="shrink-0">{pill.label}</StatusPill>
        <IconButton
          tone={d?.enabled ? 'default' : 'primary'}
          size="sm"
          busy={busy}
          disabled={busy || !d}
          label={
            busy
              ? d?.enabled
                ? t('adminUi.disabling')
                : t('adminUi.settingUp')
              : d?.enabled
                ? t('adminUi.disable')
                : d?.installed
                  ? t('adminUi.enable')
                  : t('adminUi.installAndEnable')
          }
          onClick={toggle}
        >
          <Icon name={d?.enabled ? 'stop' : 'play'} size={14} />
        </IconButton>
        {d?.enabled && !notServed ? (
          <IconButton
            busy={isBusy(`adminui-open-${row.key}`)}
            size="sm"
            label={t('adminUi.open')}
            onClick={() =>
              void runAction({
                key: `adminui-open-${row.key}`,
                successToast: false,
                run: () => envkit.shell.openExternal(httpsUrl(d.hostname, configHttpsPort(config))),
              })
            }
          >
            <Icon name="external" size={14} />
          </IconButton>
        ) : null}
      </div>
    </div>
  );
});

/** Optional database admin UIs: pgAdmin (PostgreSQL) and mongo-express (MongoDB). */
const AdminUiSection = memo(function AdminUiSection({
  adminUi: s,
  bundled,
  onReload,
}: {
  adminUi: ServicesPageExtras['adminUi'];
  bundled: BundledService[];
  onReload: () => Promise<void>;
}) {
  const { t } = useTranslation();
  // The overview search narrows these cards too, so a query never leaves them
  // showing outside the "Showing N of M" count.
  const [query] = useServiceQuery();

  const dbInstalled = (id: string) => bundled.find((svc) => svc.id === id)?.installed ?? false;

  const rows = (
    [
      {
        key: 'pgadmin',
        progressKind: 'pgadmin',
        logoId: 'postgres',
        title: t('adminUi.pgAdminTitle'),
        d: s.pgadmin,
        set: (e: boolean) => envkit.adminUi.setPgAdmin(e),
        show: dbInstalled('postgres') && pgAdminAvailable(),
      },
      {
        key: 'mongo',
        progressKind: 'mongoExpress',
        logoId: 'mongodb',
        title: t('adminUi.mongoTitle'),
        d: s.mongoExpress,
        set: (e: boolean) => envkit.adminUi.setMongoExpress(e),
        show: dbInstalled('mongodb'),
      },
    ] as const
  ).filter((r) => r.show && matchesServiceQuery([r.title, r.key, r.logoId], query));

  if (rows.length === 0) return null;

  return (
    <div className="flex flex-col gap-2">
      <h3 className={SUBHEADING}>
        {t('adminUi.title')}
      </h3>
      {/* Row-shaped cards (title + pill + actions on one line) need more width
          than the 14rem service grid gives, so they use the two-column layout. */}
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        {rows.map((r) => (
          <AdminUiCard key={r.key} row={r} onReload={onReload} />
        ))}
      </div>
    </div>
  );
});
