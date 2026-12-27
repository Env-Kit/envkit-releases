import { StrictMode, useCallback, useEffect, useRef, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { AppContextMenu } from '@/components/ui/ContextMenu';
import { useTranslation } from 'react-i18next';
import './globals.css';
import { Icon } from '@/components/Icon';
import { SiteIcon } from '@/components/SiteIcon';
import { ServiceLogo } from '@/components/ServiceLogo';
import { StateMark, useStateLabel } from '@/components/dashboard/StateMark';
import { Dropdown } from '@/components/ui/Dropdown';
import { Badge, Button, IconButton } from '@/components/ui/primitives';
import { isInactiveWebServer, serviceState, type ServiceState } from '@/lib/dashboard-model';
import { coerceWebServer } from '../../shared/web-server';
import type { Site } from '@/lib/types';
import { envkit } from '@/lib/envkit';
import i18n, { getInitialLanguage, applyLanguageAttrs, loadWindowLanguage } from '@/lib/i18n';
import { prettifyError } from '@/lib/pretty-error';
import { installTruncatedTitles } from '@/lib/truncated-title';
import {
  getInitialPreference,
  getInitialTheme,
  applyThemeClass,
  storePreference,
  subscribeResolvedTheme,
  tellMainTheme,
  type Theme,
} from '@/lib/theme';
import { useVisibilityPausedInterval } from '@/lib/use-visibility-paused-interval';
import { installWindowHiddenBridge } from '@/lib/window-hidden';
import { cn } from '@/lib/utils';
import {
  TRAY_PAIR_BUTTON,
  TRAY_PAIR_ROW,
  TRAY_TEXT_BUTTON,
  TRAY_TEXT_LABEL,
  TRAY_TILE_TITLE,
  applySquarePopoverRoot,
  trayCardCorners,
} from '@/lib/tray-card';
import { serviceDisplay } from '@/lib/mysql-engine';
import { minioStartLocked } from '@/lib/silo';
import { siteUrl } from '@/lib/site-url';
import { hiddenSet } from '@/lib/hidden-items';
import { RUNTIME_ROWS } from '@/lib/constants';
import { loadSupporter } from '@/lib/supporter';
import type { AppConfig } from '@/lib/types';

/** The tray lists runtimes ("php-fpm"); hidden services are stored by bundled id ("php"). */
const BUNDLED_OF_RUNTIME: Readonly<Record<string, string>> = Object.fromEntries(RUNTIME_ROWS.map((r) => [r.runtime, r.bundledId]));

interface Svc {
  name: string;
  state: string;
  port?: string;
  /** Per-version entries ('php-isolated', 'mysql-instance') — hidden from the tray. */
  kind?: string;
}
interface Status {
  services: Svc[];
  /** Catalog rows — only the mysql row's installed version is read here. */
  bundledServices?: Array<{ id: string; installedVersion?: string | null }>;
  /** Web servers turned on next to the selected one: counted, like on the Dashboard. */
  extraWebServers?: Array<{ id: string }>;
}

const LABELS: Record<string, string> = {
  // The same names as the app's pages ("Nginx", not "NGINX"); every web server has one.
  nginx: 'Nginx',
  apache: 'Apache',
  caddy: 'Caddy',
  frankenphp: 'FrankenPHP',
  'php-fpm': 'PHP',
  mysql: 'MySQL',
  postgres: 'PostgreSQL',
  redis: 'Redis',
  mongodb: 'MongoDB',
  mailpit: 'Mailpit',
  memcached: 'Memcached',
  meilisearch: 'Meilisearch',
  minio: 'MinIO',
  mercure: 'Mercure',
  valkey: 'Valkey',
  typesense: 'Typesense',
  rustfs: 'RustFS',
  silo: 'SILO',
  opensearch: 'OpenSearch',
  rabbitmq: 'RabbitMQ',
  tomcat: 'Tomcat',
  ftp: 'FTP',
};
const label = (n: string) => LABELS[n] ?? n;

/** Brand mark per engine service name (php-fpm is PHP's FastCGI pool). */
const LOGO_ID: Record<string, string> = { 'php-fpm': 'php' };

const WEB_SERVERS = new Set(['nginx', 'apache', 'caddy', 'frankenphp']);

/** Segment colour per state for the stack meter (the count beside it carries the meaning). */
const SEGMENT: Record<ServiceState, string> = {
  running: 'bg-success',
  starting: 'bg-warning',
  error: 'bg-danger',
  stopped: 'bg-border',
  notSetUp: 'bg-border',
};

type Tab = 'services' | 'sites';

/** Quiet icon-only footer control (name in the tooltip + accessible label). */
function FooterIcon({
  icon,
  label: text,
  onClick,
}: {
  icon: Parameters<typeof Icon>[0]['name'];
  label: string;
  onClick: () => void;
}) {
  return (
    <IconButton size="sm" label={text} className="size-7 border-transparent bg-transparent text-text-muted" onClick={onClick}>
      <Icon name={icon} size={15} aria-hidden />
    </IconButton>
  );
}

/** A small titled tile under the stack card. */
function Tile({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div className="flex min-w-0 flex-col gap-1.5 rounded-xl bg-surface-raised/70 px-3 py-2.5 ring-1 ring-inset ring-border">
      <span className={TRAY_TILE_TITLE}>{title}</span>
      {children}
    </div>
  );
}

function TrayPopover() {
  const { t } = useTranslation();
  const stateLabel = useStateLabel();
  const [status, setStatus] = useState<Status>({ services: [] });
  const [phpVersions, setPhpVersions] = useState<string[]>([]);
  const [activePhp, setActivePhp] = useState('');
  const [phpDefaultFixed, setPhpDefaultFixed] = useState(false);
  const [replacesMinio, setReplacesMinio] = useState(false);
  // Hidden sites/services: left out of the lists below, still in the counts.
  const [general, setGeneral] = useState<AppConfig['general'] | undefined>(undefined);
  const [busy, setBusy] = useState<string | null>(null);
  const [theme, setTheme] = useState<Theme>(getInitialTheme);
  const [dataDir, setDataDir] = useState('');
  const [tab, setTab] = useState<Tab>('services');
  const [sites, setSites] = useState<Site[] | null>(null);
  // A failed start/stop shows briefly inline — the popover has no toasts.
  const [error, setError] = useState<string | null>(null);
  // The service whose own start/stop failed, so its row reads "Failed" too.
  const [failed, setFailed] = useState<string | null>(null);
  const errorTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => {
    if (errorTimer.current) clearTimeout(errorTimer.current);
  }, []);

  // The 2s tick uses the cheap live snapshot — the full envkit.status() runs
  // port-conflict scans + SSL checks + a catalog rebuild, far too heavy to pay
  // every 2 seconds from a popover that only shows service rows.
  const refresh = useCallback(async () => {
    try {
      setStatus((await envkit.statusLive()) as Status);
    } catch {
      // ignore
    }
  }, []);

  // PHP versions/default change rarely — fetch on mount, focus, and after an
  // action, not on every status tick. Same for "Switch to SILO" (SILO's page).
  const refreshPhp = useCallback(async () => {
    envkit.silo
      .info()
      .then((info) => setReplacesMinio(info.replacesMinio === true))
      .catch(() => {});
    (envkit.config() as Promise<AppConfig>)
      .then((c) => {
        setGeneral(c?.general);
        // The popover is its own page: paint the supporter theme (Gold, Midnight…) like the
        // main window's SupporterRuntime does, or it stayed on the default mint.
        void loadSupporter((c?.general ?? null) as Record<string, unknown> | null).catch(() => {});
      })
      .catch(() => {});
    try {
      const [versions, current, fixed] = await Promise.all([
        envkit.php.versions(),
        envkit.php.defaultVersion(),
        envkit.php.defaultFixed?.() ?? Promise.resolve(false),
      ]);
      setPhpVersions(versions);
      setActivePhp(current);
      setPhpDefaultFixed(fixed);
    } catch {
      // PHP not installed
    }
    try {
      setSites((await envkit.sites()) as Site[]);
    } catch {
      setSites((prev) => prev ?? []);
    }
  }, []);

  // Apply + follow the theme. It can change in the main window (storage event)
  // or be re-read whenever the popover regains focus.
  useEffect(() => {
    applyThemeClass(theme);
    // Keep main's themeSource (the vibrant material) in step even when the main
    // window is unloaded — the stored preference is already current here.
    tellMainTheme(getInitialPreference());
  }, [theme]);
  useEffect(() => {
    // The main window may have picked "system": follow the resolved theme, and
    // the OS appearance while that preference is set.
    const unsubscribeTheme = subscribeResolvedTheme(setTheme);
    const onFocus = () => {
      setTheme(getInitialTheme());
      // The language may have changed in the main window; its bundle is
      // code-split, so load it before switching.
      const lang = getInitialLanguage();
      void loadWindowLanguage(lang).then(() => {
        void i18n.changeLanguage(lang);
        applyLanguageAttrs(lang);
      });
      applyLanguageAttrs(lang);
      void refresh();
      void refreshPhp();
    };
    window.addEventListener('focus', onFocus);
    return () => {
      unsubscribeTheme();
      window.removeEventListener('focus', onFocus);
    };
  }, [refresh, refreshPhp]);

  // A quick flip stays a two-way toggle here; it picks an explicit theme (so a
  // "system" preference ends — the title-bar menu in the main window has all three).
  const toggleTheme = () => {
    setTheme((prev) => {
      const next: Theme = prev === 'dark' ? 'light' : 'dark';
      storePreference(next);
      return next;
    });
  };

  useEffect(() => {
    void refresh();
    void refreshPhp();
    envkit.settings
      .paths()
      .then((p) => setDataDir(p.dataDir))
      .catch(() => {});
  }, [refresh, refreshPhp]);

  // The tray popover window stays alive (hidden, not destroyed) when dismissed,
  // so poll only while it's actually shown — pause the 2s status refresh when
  // hidden and refresh once on reopen, instead of pinning a core in the tray.
  useVisibilityPausedInterval(() => void refresh(), 2000);

  // Per-version entries (isolated PHP pools, extra MySQL/MariaDB servers) ride
  // the snapshot for ServiceDetail; keep the tray list/count to top-level services.
  // Not-installed services (`not_configured`, no binary) can't be started from
  // here and would inflate the count; the Services page is where they install.
  // A stopped MinIO while SILO stands in for it can't start (its Start only threw),
  // so it is left out like an uninstalled service.
  // An inactive web server (not the selected one, not turned on as an extra one) has no Start
  // on the Services page and no row on the Dashboard: left out here too, so the counts match.
  const webId = coerceWebServer(general?.web_server);
  const services = (status.services ?? []).filter(
    (s) =>
      !s.kind &&
      s.state !== 'not_configured' &&
      !minioStartLocked(s.name, replacesMinio, s.state === 'running') &&
      !isInactiveWebServer(s.name, webId, status.extraWebServers, s.state === 'running'),
  );
  const runningCount = services.filter((s) => s.state === 'running').length;

  const act = async (key: string, fn: () => Promise<unknown>) => {
    setBusy(key);
    if (errorTimer.current) clearTimeout(errorTimer.current);
    setError(null);
    setFailed(null);
    try {
      await fn();
    } catch (e) {
      setError(prettifyError(e));
      if (services.some((s) => s.name === key)) setFailed(key);
      errorTimer.current = setTimeout(() => setError(null), 6000);
    } finally {
      setBusy(null);
      await refresh();
      await refreshPhp();
    }
  };

  // As the Dashboard counts: FTP comes with EnvKit, so while it is off it isn't a stopped service.
  const counted = services.filter((s) => s.name !== 'ftp' || s.state !== 'stopped');
  const stopped = counted.length - runningCount;
  const rowState = (svc: Svc): ServiceState =>
    serviceState({ runtimeState: svc.state, starting: busy === svc.name, rowError: failed === svc.name });
  const states = services.map(rowState);
  const failedCount = states.filter((st) => st === 'error').length;
  const web = services.find((svc) => WEB_SERVERS.has(svc.name));
  const mysqlVersion = status.bundledServices?.find((b) => b.id === 'mysql')?.installedVersion;
  const hiddenSites = hiddenSet(general, 'sites');
  const hiddenServices = hiddenSet(general, 'services');
  const serviceHidden = (svc: Svc) => hiddenServices.has(BUNDLED_OF_RUNTIME[svc.name] ?? svc.name);
  const siteList = (sites ?? []).filter((s) => !hiddenSites.has(s.name)).slice().sort((a, b) => Number(!!b.favorite) - Number(!!a.favorite) || a.name.localeCompare(b.name));

  const summary =
    services.length === 0
      ? t('tray.noServices')
      : failedCount > 0
        ? t('tray.failedCount', { n: failedCount })
        : stopped > 0
          ? t('tray.stoppedCount', { n: stopped })
          : t('tray.allRunning');

  const tabClass = (id: Tab) =>
    cn(
      'relative flex items-center gap-1.5 px-1 pb-2.5 pt-1 text-sm font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
      "after:absolute after:inset-x-0 after:-bottom-px after:h-0.5 after:rounded-full after:transition-colors after:content-['']",
      tab === id ? 'text-foreground after:bg-primary' : 'text-text-muted after:bg-transparent hover:text-foreground',
    );

  return (
    <div className={cn('flex h-screen flex-col overflow-hidden border border-border bg-surface text-foreground shadow-2xl', trayCardCorners())}>
      {/* Tabs */}
      <div className="flex items-end gap-4 border-b border-border/70 px-4 pt-3">
        <span className="pb-2 pt-1 text-sm font-bold tracking-tight">
          Env<span className="text-primary">Kit</span>
        </span>
        {/* Two tabs with the tab pattern's keys: arrows move (mirrored in RTL), one tab stop. */}
        <div
          role="tablist"
          aria-label={t('ux3.trayTabs')}
          className="flex items-end gap-4"
          onKeyDown={(e) => {
            if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight' && e.key !== 'Home' && e.key !== 'End') return;
            e.preventDefault();
            const next = e.key === 'Home' ? 'services' : e.key === 'End' ? 'sites' : tab === 'services' ? 'sites' : 'services';
            setTab(next);
            e.currentTarget.querySelector<HTMLElement>(`#tray-tab-${next}`)?.focus();
          }}
        >
          <button type="button" role="tab" id="tray-tab-services" aria-controls="tray-panel" tabIndex={tab === 'services' ? 0 : -1} aria-selected={tab === 'services'} className={tabClass('services')} onClick={() => setTab('services')}>
            {t('nav.services')}
          </button>
          <button type="button" role="tab" id="tray-tab-sites" aria-controls="tray-panel" tabIndex={tab === 'sites' ? 0 : -1} aria-selected={tab === 'sites'} className={tabClass('sites')} onClick={() => setTab('sites')}>
            {t('nav.sites')}
            {siteList.length > 0 && <Badge count tone="neutral">{siteList.length}</Badge>}
          </button>
        </div>
        <IconButton
          size="sm"
          label={theme === 'dark' ? t('titlebar.toLight') : t('titlebar.toDark')}
          className="mb-1 ms-auto size-7 border-transparent bg-transparent text-text-muted"
          onClick={toggleTheme}
        >
          {/* Shows the CURRENT theme (the label says where a click goes), per #163. */}
          <Icon name={theme === 'dark' ? 'moon' : 'sun'} size={15} aria-hidden />
        </IconButton>
      </div>

      {error && (
        <p role="alert" className="mx-3 mt-3 line-clamp-3 rounded-lg border border-danger/30 bg-danger/5 px-2.5 py-1.5 text-xs text-foreground">
          {error}
        </p>
      )}

      {tab === 'services' ? (
        <div role="tabpanel" id="tray-panel" aria-labelledby={`tray-tab-${tab}`} className="flex min-h-0 flex-1 flex-col">
          <div className="flex flex-col gap-2 px-3 pt-3">
            {/* Stack card */}
            <section
              aria-label={t('tray.runningOf', { running: runningCount, total: counted.length })}
              className="rounded-xl bg-surface-raised/70 p-3.5 ring-1 ring-inset ring-border"
            >
              <div className="flex items-start justify-between gap-3">
                <div className="flex min-w-0 flex-col gap-0.5">
                  <span className="text-sm font-medium">{t('nav.services')}</span>
                  <span className={cn('flex items-center gap-1.5 text-xs', failedCount > 0 ? 'text-danger' : 'text-text-muted')} aria-live="polite">
                    {services.length > 0 && <StateMark state={failedCount > 0 ? 'error' : stopped > 0 ? 'stopped' : 'running'} />}
                    <span className="truncate">{summary}</span>
                  </span>
                </div>
                {services.length > 0 && (
                  <span className="shrink-0 font-semibold tabular-nums leading-none tracking-[-0.02em]">
                    <span className="text-3xl">{runningCount}</span>
                    <span className="text-sm text-text-muted">/{counted.length}</span>
                  </span>
                )}
              </div>
              {services.length > 0 && (
                <>
                  <div aria-hidden className="mt-3 flex gap-1">
                    {counted.map((svc) => (
                      <span key={svc.name} className={cn('h-1.5 flex-1 rounded-full transition-colors duration-200', SEGMENT[rowState(svc)])} />
                    ))}
                  </div>
                  <div className={cn('mt-3', TRAY_PAIR_ROW)}>
                    <Button
                      size="sm"
                      variant={stopped > 0 ? 'primary' : 'ghost'}
                      className={cn(TRAY_PAIR_BUTTON, TRAY_TEXT_BUTTON)}
                      title={t('topbar.startAll')}
                      busy={busy === 'start-all'}
                      disabled={busy !== null || stopped === 0}
                      onClick={() => act('start-all', () => envkit.start())}
                    >
                      {busy !== 'start-all' && <Icon name="play" size={11} aria-hidden />}
                      <span className={TRAY_TEXT_LABEL}>{t('topbar.startAll')}</span>
                    </Button>
                    <Button
                      size="sm"
                      className={cn(TRAY_PAIR_BUTTON, TRAY_TEXT_BUTTON)}
                      title={t('topbar.stopAll')}
                      busy={busy === 'stop-all'}
                      disabled={busy !== null || runningCount === 0}
                      onClick={() => act('stop-all', () => envkit.stop())}
                    >
                      {busy !== 'stop-all' && <Icon name="stop" size={11} aria-hidden />}
                      <span className={TRAY_TEXT_LABEL}>{t('topbar.stopAll')}</span>
                    </Button>
                  </div>
                </>
              )}
            </section>

            {(web || phpVersions.length > 0) && (
              <div className="grid grid-cols-2 gap-2">
                <Tile title={t('tray.webServer')}>
                  {web ? (
                    <span className="flex min-w-0 items-baseline gap-1.5">
                      <span className="truncate text-sm font-semibold">{label(web.name)}</span>
                      {web.state === 'running' && web.port && (
                        <span dir="ltr" className="truncate font-mono text-xs text-text-muted">
                          {web.port.split(' · ')[0]}
                        </span>
                      )}
                    </span>
                  ) : (
                    <span className="text-sm text-text-muted">—</span>
                  )}
                </Tile>
                <Tile title={t('tray.defaultPhp')}>
                  {phpVersions.length > 0 && phpDefaultFixed ? (
                    <span className="truncate text-sm font-semibold">{activePhp}</span>
                  ) : phpVersions.length > 0 ? (
                    <Dropdown
                      className="-mx-1 w-[calc(100%+0.5rem)]"
                      controlSize="sm"
                      ariaLabel={t('tray.defaultPhp')}
                      disabled={busy?.startsWith('php-')}
                      value={activePhp}
                      onChange={(v) => void act(`php-${v}`, () => envkit.php.setDefault(v))}
                      options={phpVersions.map((v) => ({ value: v, label: v }))}
                    />
                  ) : (
                    <span className="text-sm text-text-muted">—</span>
                  )}
                </Tile>
              </div>
            )}
          </div>

          <div className="flex items-center justify-between px-5 pb-1 pt-3 text-xs text-text-muted" aria-hidden>
            <span>{t('tray.colName')}</span>
            <span>{t('tray.colStatus')}</span>
          </div>
          <ul aria-label={t('nav.services')} className="min-h-0 flex-1 overflow-y-auto px-3 pb-2">
            {services.map((svc, i) => {
              if (serviceHidden(svc)) return null;
              const state = states[i];
              const running = svc.state === 'running';
              const { name, logoId } = serviceDisplay(svc.name, label(svc.name), LOGO_ID[svc.name] ?? svc.name, mysqlVersion);
              return (
                <li key={svc.name} className="flex h-9 items-center gap-2.5 rounded-lg ps-2 pe-1 transition-colors hover:bg-surface-raised/80">
                  <ServiceLogo id={logoId} size={16} title={name} />
                  <span className="min-w-0 flex-1 truncate text-sm font-medium">{name}</span>
                  <span className={cn('flex shrink-0 items-center gap-1.5 text-xs', state === 'error' ? 'text-danger' : 'text-text-muted')}>
                    <StateMark state={state} />
                    {running && svc.port ? (
                      <>
                        <span className="sr-only">{stateLabel(state)}</span>
                        <span dir="ltr" className="font-mono tabular-nums">
                          {svc.port}
                        </span>
                      </>
                    ) : (
                      <span>{stateLabel(state)}</span>
                    )}
                  </span>
                  <IconButton
                    size="sm"
                    tone={running ? 'danger' : 'primary'}
                    label={`${running ? t('common.stop') : t('common.start')} ${name}`}
                    busy={busy === svc.name}
                    disabled={busy !== null && busy !== svc.name}
                    className="size-7 border-transparent bg-transparent"
                    onClick={() => act(svc.name, () => (running ? envkit.service.stop(svc.name) : envkit.service.start(svc.name)))}
                  >
                    <Icon name={running ? 'stop' : 'play'} size={12} aria-hidden />
                  </IconButton>
                </li>
              );
            })}
          </ul>
        </div>
      ) : (
        <div role="tabpanel" id="tray-panel" aria-labelledby={`tray-tab-${tab}`} className="flex min-h-0 flex-1 flex-col">
          {siteList.length === 0 ? (
            <div className="flex flex-1 flex-col items-center justify-center gap-3 px-6 text-center">
              <span className="text-sm text-text-muted">{sites === null ? '…' : sites.length > 0 ? t('sites.hide.allHidden') : t('tray.noSites')}</span>
              {sites !== null && (
                <Button size="sm" onClick={() => envkit.tray.open('/sites')}>
                  {t('nav.sites')}
                </Button>
              )}
            </div>
          ) : (
            <ul aria-label={t('nav.sites')} className="min-h-0 flex-1 overflow-y-auto px-3 py-2">
              {siteList.map((site) => {
                const off = site.enabled === false;
                return (
                  <li key={site.name} className={cn('flex h-11 items-center gap-2.5 rounded-lg ps-2 pe-1 transition-colors hover:bg-surface-raised/80', off && 'opacity-60')}>
                    <SiteIcon site={site} size={18} />
                    <button
                      type="button"
                      className="flex min-w-0 flex-1 flex-col items-start rounded-sm text-start focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
                      onClick={() => envkit.tray.open(`/sites/${encodeURIComponent(site.name)}`)}
                    >
                      <span className="max-w-full truncate text-sm font-medium">{site.name}</span>
                      <span dir="ltr" className="max-w-full truncate font-mono text-xs text-text-muted">
                        {site.hostname}
                      </span>
                    </button>
                    {site.favorite && <Icon name="starFilled" size={12} className="shrink-0 text-warning" aria-hidden />}
                    <IconButton
                      size="sm"
                      tone="primary"
                      label={`${t('tray.openSite')}: ${site.hostname}`}
                      disabled={off}
                      className="size-7 border-transparent bg-transparent"
                      onClick={() => void envkit.shell.openExternal(siteUrl(site))}
                    >
                      <Icon name="external" size={13} aria-hidden />
                    </IconButton>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      )}

      <footer className="flex items-center gap-0.5 border-t border-border/70 px-2 py-1.5">
        <FooterIcon icon="settings" label={t('nav.settings')} onClick={() => envkit.tray.open('/settings')} />
        <FooterIcon icon="mail" label={t('tray.mail')} onClick={() => envkit.tray.open('/mailpit')} />
        <FooterIcon icon="log" label={t('tray.logViewer')} onClick={() => envkit.tray.open('/logs')} />
        <FooterIcon icon="folder" label={t('tray.openConfigFiles')} onClick={() => dataDir && void envkit.settings.openPath(dataDir)} />
        <Button
          size="sm"
          className={cn('ms-auto border-transparent bg-transparent px-2.5', TRAY_TEXT_BUTTON)}
          title={t('tray.openEnvKit')}
          onClick={() => envkit.tray.open('/')}
        >
          <span className={TRAY_TEXT_LABEL}>{t('tray.openEnvKit')}</span>
        </Button>
        <IconButton
          size="sm"
          label={t('tray.quit')}
          className="size-7 shrink-0 border-transparent bg-transparent text-text-secondary hover:bg-danger/10 hover:text-danger"
          onClick={() => envkit.tray.quit()}
        >
          <Icon name="power" size={15} aria-hidden />
        </IconButton>
      </footer>
    </div>
  );
}

// A hidden popover may keep reporting itself visible (an unthrottled webview): take
// document.hidden from the window's own hidden state too, so the 2s poll above stops while the
// popover is closed (Electron never sends it to the popover, so there it is a no-op).
installWindowHiddenBridge(envkit.window.onHidden);
// Cut-off site and service names show their full text on hover (#223).
installTruncatedTitles();
// Square #root too where the card is square (#235: its rounded clip left black corners).
applySquarePopoverRoot();

// i18n is initialized on import of '@/lib/i18n' (with the persisted language);
// set the document direction (RTL for Arabic) before first paint, and load the
// (code-split) non-English bundle before render so there's no English flash.
applyLanguageAttrs(getInitialLanguage());
await loadWindowLanguage(getInitialLanguage());
applyLanguageAttrs(getInitialLanguage());

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <TrayPopover />
    <AppContextMenu />
  </StrictMode>,
);
