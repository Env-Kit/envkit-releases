import { formatBytes } from '@/lib/format';
import { noteRecentSite } from '@/lib/recent-sites';
import type { ServicePorts, SiteCheck } from '@shared/ipc';
import { useAppShortcuts } from '@/lib/use-app-shortcuts';
import { useUnloadGuard } from '@/lib/use-unload-guard';
import { SupporterRuntime } from '@/components/supporter';
import { webServerOffered } from '@/lib/web-server-offer';
import {
  lazy,
  memo,
  Suspense,
  useCallback,
  useEffect,
  useRef,
  useState,
  type ComponentType,
  type KeyboardEvent as ReactKeyboardEvent,
} from 'react';
import { HashRouter, Navigate, Route, Routes, useLocation, useNavigate } from 'react-router-dom';
import { Trans, useTranslation } from 'react-i18next';
import type { TFunction } from 'i18next';
import { AppBackground } from '@/components/shell/AppBackground';
import { GlobalProgressBar } from '@/components/shell/GlobalProgressBar';
import { Icon } from '@/components/Icon';
import { Anim } from '@/components/ui/Anim';
import { TitleBar } from '@/components/shell/TitleBar';
import { WindowControls } from '@/components/shell/WindowControls';
import { Skeleton, SkeletonGroup } from '@/components/ui/Skeleton';
import { EnvKitLogo } from '@/components/EnvKitLogo';
import { Sidebar } from '@/components/shell/Sidebar';
import { Splash } from '@/components/shell/Splash';
import { extensions } from '@extensions';
import { ExtensionShell } from '@/extensions/Part';
import { PollsPanel } from '@/components/shell/PollsPanel';
import { TopBar } from '@/components/shell/TopBar';
import { bundledById, useStore } from '@/lib/store';
import { mysqlEngineName } from '@/lib/mysql-engine';
import { useVibrancy } from '@/lib/window-material';
import { animateSectionEntrance, pageWrapperClass } from '@/lib/page-layout';
import { ENVKIT_DISCORD_URL, ENVKIT_GITHUB_URL } from '@/lib/constants';
import { Badge, Button, Callout, Checkbox, FieldError, Input, ProgressBar, Spinner } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { envkit } from '@/lib/envkit';
import { receiveTab } from '@/pages/files/files-tabs';
import { TabDropRing } from '@/components/shell/TabDropRing';
import { DownloadLatestButton, canDownloadLatest } from '@/components/DownloadLatestButton';
import { prettifyError } from '@/lib/pretty-error';
import { useToast } from '@/lib/toast';
import { UpdateNotice } from '@/components/UpdateNotice';
import { SwitchNotice } from '@/components/SwitchNotice';
import { AnnouncementBanner } from '@/components/AnnouncementBanner';
import { ElevationAccountNotice } from '@/components/ElevationAccountNotice';
import { FeedbackModal } from '@/components/FeedbackModal';
import { LeaveGuard } from '@/components/LeaveGuard';
import { StarPrompt } from '@/components/StarPrompt';
import { SystemPathCleanupDialog } from '@/components/SystemPathCleanup';
import { portConflict, serviceOnPort } from '@/lib/port-conflict';
import { recordFeatureSeen } from '@/lib/seen-feature';
import { rereadPortHolders, usePortHolder } from '@/lib/use-port-holder';
import { WelcomeTour, REPLAY_TOUR_EVENT } from '@/components/WelcomeTour';
import { ServiceLogo } from '@/components/ServiceLogo';
import { FrameworkLogo } from '@/components/FrameworkLogo';
import { ToolTile } from '@/components/tools/ToolMark';
import { WampHeldNotice } from '@/components/tools/WampHeldNotice';
import { NodeTile } from '@/components/dashboard/NodeTile';
import {
  ChoiceCard,
  OnboardBackdrop,
  OnboardGroupLabel,
  OnboardHeading,
  OnboardStepper,
  ToolLogo,
} from '@/components/onboarding/OnboardParts';
import { DrawnCheck, OnboardPage, ProjectScene, RISE, Rise, RollingCount, SiteLiveScene, ToolStack, WholeWidth } from '@/components/onboarding/OnboardMotion';
import { GLIDE, POP, REFLOW } from '@/lib/springs';
import { motion } from 'motion/react';
import { cn } from '@/lib/utils';
import { prefetchRoutesIdle } from '@/lib/prefetch-routes';
import { ROUTE_PAGES } from '@/lib/route-modules';
import type { RoutePage } from '@/lib/route-page';
import { useDocumentHiddenClass } from '@/lib/motion';
import { track, trackSiteOpen } from '@/lib/analytics';
import { recordActiveDay } from '@/lib/support-prompt';
import {
  classifyFirstSiteError,
  firstSiteFailCode,
  firstSiteBaseName,
  firstSiteOptions,
  onboardingDoneRoute,
  pickFreeSiteName,
  planFirstSiteAttempt,
  shouldRenameAfterError,
  siteNameFromFolder,
  webServerStartFailure,
  type FirstSiteAttempt,
  type FirstSiteErrorKind,
  type FirstSiteFailure,
  type FirstSiteStarter,
} from '@/lib/first-site';
import {
  defaultWebServer,
  onboardingPlan,
  projectPlan,
  OPEN_ONBOARDING_EVENT,
  type OpenOnboardingWith,
  pathIdCommands,
  showFirstSiteStep,
  toolPathIds,
  backupRestoreIncomplete,
  toolsLeftUninstalled,
  gitToolState,
  droppedFileName,
  type ConfigImportSummary,
  type OnboardToolId,
  type OnboardWebServerId,
} from '@/lib/onboarding-plan';
import { siteHostnameFor } from '@shared/site-hostname';
import { useLanguage } from '@/lib/i18n';
import type { Site, Status } from '@/lib/types';
import { siteStackLabel } from '@/lib/framework';
import type { HerdDetected, LaragonDetected, ProjectInspection, WampDetected, XamppDetected } from '@shared/ipc';
import {
  routePattern,
  type OnboardingGoal,
  type OnboardingPath,
  type OnboardingSkipStep,
} from '@shared/analytics-events';
import { httpsUrl } from '@shared/site-url';
import { configHttpsPort, siteAuthority } from '@/lib/site-url';

/**
 * A route page: rendered at once when its chunk is already loaded (warmed by
 * prefetch-routes), through React.lazy otherwise (route-page.ts says why).
 * Decided once per mount, so a page never switches between the two while shown.
 */
function routePage(entry: RoutePage): ComponentType {
  const Lazy = lazy(() => entry.load().then((c) => ({ default: c })));
  return function RoutePageView() {
    const [Loaded] = useState(() => entry.loaded());
    return Loaded ? <Loaded /> : <Lazy />;
  };
}
const Dashboard = routePage(ROUTE_PAGES.Dashboard);
const Sites = routePage(ROUTE_PAGES.Sites);
const SiteDetail = routePage(ROUTE_PAGES.SiteDetail);
const Services = routePage(ROUTE_PAGES.Services);
const ServicesLayout = routePage(ROUTE_PAGES.ServicesLayout);
const Databases = routePage(ROUTE_PAGES.Databases);
const ServiceDetail = routePage(ROUTE_PAGES.ServiceDetail);
const Logs = routePage(ROUTE_PAGES.Logs);
const Mailpit = routePage(ROUTE_PAGES.Mailpit);
const Settings = routePage(ROUTE_PAGES.Settings);
const Tools = routePage(ROUTE_PAGES.Tools);
const Cron = routePage(ROUTE_PAGES.Cron);
const Monitor = routePage(ROUTE_PAGES.Monitor);
const Dumps = routePage(ROUTE_PAGES.Dumps);
const Secrets = routePage(ROUTE_PAGES.Secrets);
const Files = routePage(ROUTE_PAGES.Files);
const Ai = routePage(ROUTE_PAGES.Ai);
const Ssh = routePage(ROUTE_PAGES.Ssh);


/** /servers in a build with the SSH engine: the SSH section, not any sub-page. */
const isSshRoute = (pathname: string) => !!envkit.ssh && /^\/servers\/?$/.test(pathname);

/**
 * The SSH section stays mounted once opened: leaving /servers only hides it. Re-mounting
 * re-attached every terminal, re-listed every SFTP folder and re-parsed the open files, so coming
 * back took seconds. Its terminals refit when shown again
 * (ResizeObserver); while hidden it renders nothing new.
 */
function KeptSsh() {
  const { pathname } = useLocation();
  const on = isSshRoute(pathname);
  const [seen, setSeen] = useState(on);
  useEffect(() => {
    if (on) setSeen(true);
  }, [on]);
  if (!seen) return null;
  return (
    <div className="h-full" hidden={!on} data-kept-alive="ssh">
      <Suspense fallback={<PageFallback />}>
        <Ssh />
      </Suspense>
    </div>
  );
}
const EXTENSION_ROUTES = extensions.pages.flatMap((p) => p.routes.map((r) => ({ path: r.path, Page: routePage(r.page) })));
/** The extension's pages an address is under. */
const extensionPages = (pathname: string) => extensions.pages.find((p) => pathname === p.base || pathname.startsWith(`${p.base}/`));

/**
 * Re-mounts (and so re-plays `.page-in`) when the top-level section changes —
 * /sites → /services — but not inside a section (/services/nginx →
 * /services/redis animates its own pane), so a detail switch never flashes
 * the whole page.
 */
function PageTransition({ children }: { children: React.ReactNode }) {
  const { pathname } = useLocation();
  const section = pathname.split('/')[1] ?? '';
  // Fast moves through the sidebar skip the entrance (animateSectionEntrance), the
  // page's own panes and tab panels included (`.quiet-entrance`, for this visit:
  // removing it later would start their entrances then, a late flash).
  // The first paint never animates either: the app opens into a task, already in place.
  const last = useRef<{ section: string; at: number | null; animate: boolean }>({ section, at: null, animate: false });
  if (last.current.section !== section) {
    const now = performance.now();
    last.current = { section, at: now, animate: animateSectionEntrance(now, last.current.at) };
  }
  const { animate } = last.current;
  // On the SSH section the routes render nothing (KeptSsh draws it): no full-height wrapper above it.
  if (isSshRoute(pathname)) return <>{children}</>;
  return (
    <div key={section} className={cn(pageWrapperClass(section, animate), !animate && 'quiet-entrance')}>
      {children}
    </div>
  );
}

/**
 * Shown while a page's code chunk loads (first visit before the prefetch
 * landed). A skeleton in the shape every page shares — a toolbar row, then
 * panels — fading in after 120 ms, so a quick load shows nothing at all and a
 * slow one never shows a blank pane.
 */
function PageFallback() {
  const { t } = useTranslation();
  return (
    <SkeletonGroup label={t('common.loading')} className="flex flex-col gap-5" data-page-fallback="">
      <div className="flex items-center gap-3">
        <Skeleton className="h-8 w-56" />
        <Skeleton className="h-8 w-24" />
        <Skeleton className="ms-auto h-8 w-28" />
      </div>
      <Skeleton className="h-40 w-full rounded-xl" />
      <div className="grid gap-5 sm:grid-cols-2">
        <Skeleton className="h-28 rounded-xl" />
        <Skeleton className="h-28 rounded-xl" />
      </div>
    </SkeletonGroup>
  );
}

function pageTitle(pathname: string, status: Status | null, t: TFunction): string {
  const raw = pathname.replace(/\/+$/, '') || '/';
  const own = extensionPages(raw);
  if (own) return t(own.titleKey);
  if (raw.startsWith('/services/')) {
    const id = raw.split('/')[2];
    const svc = bundledById(status, id);
    // One service id, two engines: the active one's name, both while none is active.
    if (id === 'mysql') return svc?.installed && svc.installedVersion ? mysqlEngineName(svc.installedVersion) : 'MySQL / MariaDB';
    return svc?.name ?? t('title.service');
  }
  if (raw.startsWith('/sites/')) {
    const name = decodeURIComponent(raw.split('/')[2] ?? '');
    const site = status?.sites?.find((s) => s.name === name);
    return site?.hostname ?? name ?? t('title.site');
  }
  if (raw === '/sites') return t('nav.sites');
  if (raw === '/services') return t('nav.services');
  if (raw === '/databases' || raw.startsWith('/databases/')) return t('nav.databases');
  if (raw === '/ai') return t('nav.ai');
  if (raw === '/logs') return t('nav.logs');
  if (raw === '/mailpit') return t('nav.mailpit');
  if (raw === '/tools') return t('nav.tools');
  if (raw === '/cron') return t('nav.cron');
  if (raw === '/monitor') return t('nav.monitor');
  if (raw === '/dumps') return t('nav.dumps');
  if (raw === '/secrets') return t('nav.secrets');
  if (raw === '/files') return t('nav.files');
  if (raw === '/servers') return t('nav.servers');
  if (raw === '/settings') return t('nav.settings');
  return t('nav.dashboard');
}

function BootErrorBanner({ message }: { message: string }) {
  const { t } = useTranslation();
  return (
    <Callout role="alert" tone="danger" flush title={t('boot.failedTitle')} className="border-b border-t-0 px-6 py-4">
      <pre className="whitespace-pre-wrap font-mono text-xs">{message}</pre>
      <p className="mt-2">
        <Trans i18nKey="boot.rebuildHint" components={{ code: <code /> }} />
      </p>
      {/* The way out that needs no engine (the new app only; classic draws nothing here): an
          engine that can't start can't update the app either (Smart App Control blocking it, say). */}
      {canDownloadLatest() && (
        <div className="mt-3 flex flex-wrap items-center gap-3">
          <DownloadLatestButton />
          <span className="text-xs text-text-secondary">{t('boot.downloadLatestHint')}</span>
        </div>
      )}
    </Callout>
  );
}

const SIDEBAR_KEY = 'envkit-sidebar-collapsed';
const ONBOARDED_KEY = 'envkit-onboarded';

type OnboardStep =
  | 'goal'
  | 'install'
  | 'site'
  | 'import'
  | 'laragon'
  | 'herd'
  | 'xampp'
  | 'wamp'
  | 'success';
const ALL_ONBOARD_WEB_SERVERS: {
  id: OnboardWebServerId;
  label: string;
  /** i18n key of the one-line description. */
  blurbKey: string;
  recommended?: boolean;
}[] = [
  { id: 'nginx', label: 'Nginx', blurbKey: 'ux2.onboarding.blurbNginx', recommended: true },
  { id: 'apache', label: 'Apache', blurbKey: 'ux2.onboarding.blurbApache' },
  { id: 'caddy', label: 'Caddy', blurbKey: 'ux2.onboarding.blurbCaddy' },
  { id: 'frankenphp', label: 'FrankenPHP', blurbKey: 'ux2.onboarding.blurbFrankenphp' },
];
// Apache: Windows, and macOS in the new app (its own httpd build); classic on macOS has none,
// so offering it there would be a dead end (lib/web-server-offer.ts decides).
const ONBOARD_WEB_SERVERS = ALL_ONBOARD_WEB_SERVERS.filter((w) =>
  webServerOffered(w.id, envkit.platform as NodeJS.Platform),
);
const ONBOARD_WEB_SERVER_IDS = ONBOARD_WEB_SERVERS.map((w) => w.id);
const webServerLabel = (id: OnboardWebServerId) => ALL_ONBOARD_WEB_SERVERS.find((w) => w.id === id)?.label ?? id;
type LaragonPhase = 'detect' | 'confirm' | 'importing' | 'result';
type HerdPhase = 'detect' | 'confirm' | 'importing' | 'result';
type XamppPhase = 'detect' | 'confirm' | 'importing' | 'result';
type WampPhase = XamppPhase;
/** `unavailable`: not installed and this platform has no build to offer. */
type ToolState = 'unknown' | 'installed' | 'missing' | 'installing' | 'unavailable';
type SitePhase = 'choose' | 'creating' | 'error';
/** The site the wizard made, for the success screen and Done's route. */
interface CreatedSite {
  name: string;
  hostname: string;
  url: string;
  framework: string;
  /** The EnvKit CA is trusted — false means the browser will warn. */
  trusted: boolean;
  /** What its own address answered; null = it could not be asked. */
  check: SiteCheck | null;
}
type MigrateOutcome = Awaited<ReturnType<typeof envkit.sitesActions.migrateLaragon>>;
type HerdMigrateOutcome = Awaited<ReturnType<typeof envkit.sitesActions.migrateHerd>>;
type XamppMigrateOutcome = Awaited<ReturnType<typeof envkit.sitesActions.migrateXampp>>;
type WampMigrateOutcome = Awaited<ReturnType<typeof envkit.sitesActions.migrateWamp>>;

/** Minimal shape of a services-catalog entry (the IPC types it as `unknown`). */
interface OnboardCatalogEntry {
  id: string;
  installed: boolean;
  latestVersion: string | null;
  versions: { version: string }[];
}

/** One row of the install list: a bundled service or a standalone CLI. */
type ToolDef =
  | { id: string; label: string; labelKey?: string; kind: 'service'; serviceId: string }
  | { id: string; label: string; labelKey?: string; kind: 'composer' }
  | { id: string; label: string; labelKey?: string; kind: 'git' };

const ONBOARD_TOOLS: Record<OnboardToolId, ToolDef> = {
  php: { id: 'php', label: 'PHP', kind: 'service', serviceId: 'php' },
  composer: { id: 'composer', label: 'Composer', kind: 'composer' },
  mysql: { id: 'mysql', label: 'MySQL', kind: 'service', serviceId: 'mysql' },
  postgres: { id: 'postgres', label: 'PostgreSQL', kind: 'service', serviceId: 'postgres' },
  redis: { id: 'redis', label: 'Redis', kind: 'service', serviceId: 'redis' },
  nodejs: { id: 'nodejs', label: 'Node.js', kind: 'service', serviceId: 'nodejs' },
  python: { id: 'python', label: 'Python', kind: 'service', serviceId: 'python' },
  rust: { id: 'rust', label: 'Rust', kind: 'service', serviceId: 'rust' },
  go: { id: 'go', label: 'Go', kind: 'service', serviceId: 'go' },
  bun: { id: 'bun', label: 'Bun', kind: 'service', serviceId: 'bun' },
  deno: { id: 'deno', label: 'Deno', kind: 'service', serviceId: 'deno' },
  // Git Bash is a Windows thing.
  git: envkit.platform === 'win32'
    ? { id: 'git', label: 'Git (with Git Bash)', labelKey: 'ux2.onboarding.gitLabel', kind: 'git' }
    : { id: 'git', label: 'Git', kind: 'git' },
};

const webToolDef = (id: OnboardWebServerId): ToolDef => ({
  id,
  label: webServerLabel(id),
  kind: 'service',
  serviceId: id,
});

/** The cards of the "What will you build?" step. */
const ONBOARD_GOALS: { id: OnboardingGoal; title?: string; titleKey?: string; descKey: string; hue: string; logo: React.ReactNode }[] = [
  { id: 'laravel', titleKey: 'ux2.onboarding.goalLaravel', descKey: 'ux2.onboarding.goalLaravelDesc', hue: '#ff2d20', logo: <FrameworkLogo id="laravel" size={24} /> },
  { id: 'wordpress', titleKey: 'ux2.onboarding.goalWordpress', descKey: 'ux2.onboarding.goalWordpressDesc', hue: '#21759b', logo: <FrameworkLogo id="wordpress" size={24} /> },
  { id: 'node', titleKey: 'ux2.onboarding.goalNode', descKey: 'ux2.onboarding.goalNodeDesc', hue: '#5fa04e', logo: <FrameworkLogo id="node" size={24} /> },
  { id: 'python', titleKey: 'ux2.onboarding.goalPython', descKey: 'ux2.onboarding.goalPythonDesc', hue: '#3776ab', logo: <FrameworkLogo id="python" size={24} /> },
  { id: 'rust', title: 'Rust', descKey: 'ux2.onboarding.goalRustDesc', hue: '#ce7c54', logo: <ServiceLogo id="rust" size={24} /> },
  { id: 'go', title: 'Go', descKey: 'ux2.onboarding.goalGoDesc', hue: '#00add8', logo: <ServiceLogo id="go" size={24} /> },
  { id: 'bun', title: 'Bun', descKey: 'ux2.onboarding.goalBunDesc', hue: '#f3d9c1', logo: <ServiceLogo id="bun" size={24} /> },
  { id: 'deno', title: 'Deno', descKey: 'ux2.onboarding.goalDenoDesc', hue: '#70ffaf', logo: <ServiceLogo id="deno" size={24} /> },
  { id: 'mysql', title: 'MySQL', descKey: 'ux2.onboarding.goalMysqlDesc', hue: '#00758f', logo: <ServiceLogo id="mysql" size={24} /> },
  { id: 'postgres', title: 'PostgreSQL', descKey: 'ux2.onboarding.goalPostgresDesc', hue: '#336791', logo: <ServiceLogo id="postgres" size={24} /> },
  { id: 'redis', title: 'Redis', descKey: 'ux2.onboarding.goalRedisDesc', hue: '#ff4438', logo: <ServiceLogo id="redis" size={24} /> },
  { id: 'tools', titleKey: 'ux2.onboarding.goalTools', descKey: 'ux2.onboarding.goalToolsDesc', hue: '#2dd4aa', logo: <Icon name="code" size={22} /> },
];

/** The goals everyone sees; the rest wait behind "More", so a first run isn't twelve choices at once. */
const FIRST_GOALS = 4;

/** The wizard's Skip / Continue row: stays in view when the page is taller than the window. */
const ONBOARD_ACTIONS = 'sticky -bottom-8 z-10 flex flex-wrap items-center justify-between gap-3 bg-background py-3 wizard-short:-bottom-3 wizard-short:py-2.5';

/** How each first-site starter is shown (logo + brand hue + copy keys). */
const FIRST_SITE_STARTERS: Record<FirstSiteStarter, { logo: string; hue: string; titleKey: string; descKey: string }> = {
  php: { logo: 'php', hue: '#777bb4', titleKey: 'ux2.onboarding.starterPhpTitle', descKey: 'ux2.onboarding.starterPhpDesc' },
  html: { logo: 'generic', hue: '#e34f26', titleKey: 'ux2.onboarding.starterHtmlTitle', descKey: 'ux2.onboarding.starterHtmlDesc' },
  node: { logo: 'node', hue: '#5fa04e', titleKey: 'ux2.onboarding.starterNodeTitle', descKey: 'ux2.onboarding.starterNodeDesc' },
  vite: { logo: 'vite', hue: '#646cff', titleKey: 'ux2.onboarding.starterViteTitle', descKey: 'ux2.onboarding.starterViteDesc' },
  laravel: { logo: 'laravel', hue: '#ff2d20', titleKey: 'ux2.onboarding.starterLaravelTitle', descKey: 'ux2.onboarding.starterLaravelDesc' },
  wordpress: { logo: 'wordpress', hue: '#21759b', titleKey: 'ux2.onboarding.starterWordpressTitle', descKey: 'ux2.onboarding.starterWordpressDesc' },
};

/** Plain-language title + next step per first-site failure. */
const FIRST_SITE_ERRORS: Record<FirstSiteErrorKind, { titleKey: string; nextKey: string }> = {
  // A linked folder whose name another site uses (a starter moves on to the next
  // free name and only lands here once every rename is taken).
  exists: { titleKey: 'ux2.onboarding.errExistsTitle', nextKey: 'ux2.onboarding.errExistsNext' },
  runtime: { titleKey: 'ux2.onboarding.errRuntimeTitle', nextKey: 'ux2.onboarding.errRuntimeNext' },
  port: { titleKey: 'ux2.onboarding.errPortTitle', nextKey: 'ux2.onboarding.errPortNext' },
  cert: { titleKey: 'ux2.onboarding.errCertTitle', nextKey: 'ux2.onboarding.errCertNext' },
  webserver: { titleKey: 'ux2.onboarding.errWebserverTitle', nextKey: 'ux2.onboarding.errWebserverNext' },
  network: { titleKey: 'ux2.onboarding.errNetworkTitle', nextKey: 'ux2.onboarding.errNetworkNext' },
  unknown: { titleKey: 'ux2.onboarding.errUnknownTitle', nextKey: 'ux2.onboarding.errUnknownNext' },
};

/** Centered success splash with a big check — ends both onboarding paths. */
/**
 * The counts under an onboarding import's result. A line whose value is 0 or
 * empty is left out, and the box disappears when nothing is left to say.
 */
function ImportSummary({
  rows,
  notes,
}: {
  rows: [label: string, value: number | string[]][];
  /** [label, text]: the text comes from the engine (English), so it is bidi-isolated. */
  notes: [label: string, text: string][];
}) {
  const shown = rows.filter(([, v]) => (Array.isArray(v) ? v.length > 0 : v > 0));
  if (shown.length === 0 && notes.length === 0) return null;
  return (
    <div className="flex flex-col gap-1 rounded-lg border border-border bg-background/40 p-3 text-start text-xs text-text-secondary">
      {shown.map(([label, v]) => (
        <div key={label}>
          {label}: {Array.isArray(v) ? v.join(', ') : v}
        </div>
      ))}
      {notes.map(([label, text]) => (
        <div key={text} className="mt-1 text-text-secondary">
          {label && `${label}: `}
          <bdi>{text}</bdi>
        </div>
      ))}
    </div>
  );
}

/** A Laragon / XAMPP / WampServer import that added and installed nothing. */
function importNothingNew(r: {
  added: string[];
  databases: string[];
  installedVersions: string[];
  phpExtensions: string[];
}): boolean {
  return r.added.length + r.databases.length + r.installedVersions.length + r.phpExtensions.length === 0;
}

/** The site is made, but its folder has nothing to show at `/`: offer the page, not a success picture. */
function SiteNoPage({
  site,
  check,
  busy,
  onUseFolder,
  onAddPage,
  onOpen,
  onDone,
}: {
  site: CreatedSite;
  check: SiteCheck;
  busy: 'folder' | 'page' | null;
  onUseFolder: (folder: string) => void;
  onAddPage: () => void;
  onOpen: () => void;
  onDone: () => void;
}) {
  const { t } = useTranslation();
  const { pageIn, canAddPage } = check;
  return (
    <div className="mx-auto flex w-full max-w-md flex-col gap-5">
      <Rise className="flex flex-col items-center text-center">
        <span className="mb-5 grid size-14 place-items-center rounded-2xl bg-surface text-text-muted ring-1 ring-inset ring-border">
          <Icon name="folder" size={26} />
        </span>
        <h1 className="text-balance text-2xl font-semibold tracking-tight text-foreground">{t('ux2.onboarding.siteEmptyTitle')}</h1>
        <p className="mt-2 text-pretty text-sm text-text-secondary">
          <Trans
            i18nKey={pageIn ? 'ux2.onboarding.siteEmptyIn' : canAddPage ? 'ux2.onboarding.siteEmptyFolder' : 'ux2.onboarding.siteEmptyBody'}
            values={{ host: site.hostname, folder: pageIn, status: check.status }}
            components={{ mono: <bdi dir="ltr" className="font-mono" /> }}
          />
        </p>
      </Rise>
      <Rise className="flex flex-wrap items-center justify-center gap-3">
        {pageIn && (
          <Button variant="primary" busy={busy === 'folder'} disabled={busy !== null} onClick={() => onUseFolder(pageIn)}>
            {t('ux2.onboarding.useFolder', { folder: pageIn })}
          </Button>
        )}
        {canAddPage && (
          <Button variant={pageIn ? 'outline' : 'primary'} busy={busy === 'page'} disabled={busy !== null} onClick={onAddPage}>
            {t('ux2.onboarding.addStartPage')}
          </Button>
        )}
        {!pageIn && !canAddPage && (
          <Button variant="primary" onClick={onOpen}>
            <Icon name="external" size={15} />
            {t('ux2.onboarding.openSite')}
          </Button>
        )}
      </Rise>
      <Rise className="flex flex-wrap items-center justify-center gap-x-5 gap-y-1">
        <Button variant="link" size="sm" onClick={onDone}>
          {t('ux2.onboarding.done')}
        </Button>
      </Rise>
    </div>
  );
}

/** The site is made, but its own address answers with an error: say what it says, and the way on. */
function SiteProblem({
  site,
  check,
  busy,
  onRetry,
  onLogs,
  onEditor,
  onOpen,
  onDone,
}: {
  site: CreatedSite;
  check: SiteCheck;
  busy: boolean;
  onRetry: () => void;
  onLogs: () => void;
  onEditor: () => void;
  onOpen: () => void;
  onDone: () => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="mx-auto flex w-full max-w-md flex-col gap-5">
      <Rise className="text-center">
        <h1 className="text-balance text-2xl font-semibold tracking-tight text-foreground">
          {t(check.status ? 'ux2.onboarding.siteErrorTitle' : 'ux2.onboarding.siteSilentTitle')}
        </h1>
        <p className="mt-2 text-sm text-text-secondary">
          <bdi dir="ltr" className="font-mono">{site.hostname}</bdi>{' '}
          {t(check.reason === 'database' ? 'ux2.onboarding.siteErrorDatabase' : check.reason === 'packages' ? 'ux2.onboarding.siteErrorPackages' : 'ux2.onboarding.siteErrorProject')}
        </p>
      </Rise>
      {check.error && (
        <Rise>
          <pre dir="ltr" className="max-h-32 overflow-auto whitespace-pre-wrap break-words rounded-xl border border-danger/25 bg-danger/5 p-3 text-start font-mono text-xs leading-5 text-foreground">
            {check.error}
          </pre>
        </Rise>
      )}
      <Rise className="flex flex-wrap items-center justify-center gap-3">
        <Button variant="primary" busy={busy} onClick={onRetry}>
          <Icon name="refresh" size={15} />
          {t('ux2.onboarding.checkAgain')}
        </Button>
        <Button variant="outline" disabled={busy} onClick={onEditor}>
          <Icon name="code" size={15} />
          {t('sites.openInEditor')}
        </Button>
      </Rise>
      <Rise className="flex flex-wrap items-center justify-center gap-x-5 gap-y-1">
        <Button variant="link" size="sm" onClick={onLogs}>
          {t('ux2.onboarding.siteLogs')}
        </Button>
        <Button variant="link" size="sm" onClick={onOpen}>
          {t('ux2.onboarding.openAnyway')}
        </Button>
        <Button variant="link" size="sm" onClick={onDone}>
          {t('ux2.onboarding.done')}
        </Button>
      </Rise>
    </div>
  );
}

function OnboardSuccess({
  title,
  scene,
  children,
  onDone,
  nothingNew = false,
  incomplete = false,
  openSecond = false,
  onOpen,
  onTour,
}: {
  title: string;
  /** Shown instead of the plain success check. */
  scene?: React.ReactNode;
  children?: React.ReactNode;
  onDone: () => void;
  /** An import that added or installed nothing: neutral title, no success check. */
  nothingNew?: boolean;
  /** Something on the list didn't install: no success check. */
  incomplete?: boolean;
  /** Something in `children` comes before opening the site (the certificate): Open is not the main button. */
  openSecond?: boolean;
  /** A site to open: that is the main button, and nothing else asks for attention. */
  onOpen?: () => void;
  /** The guided tour, only when asked for. */
  onTour?: () => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col items-center text-center">
      {nothingNew || incomplete ? (
        <div className="mb-5 flex size-20 items-center justify-center rounded-full bg-surface text-text-muted ring-4 ring-border/60">
          <Icon name="levelInfo" size={36} />
        </div>
      ) : scene ? (
        <div className="mb-7">{scene}</div>
      ) : (
        <Anim
          name="success"
          size={80}
          className="mb-5"
          fallback={
            <div className="flex size-20 items-center justify-center rounded-full bg-primary/15 text-primary ring-4 ring-primary/10">
              <Icon name="check" size={40} />
            </div>
          }
        />
      )}
      <Rise>
        <h1 className="text-2xl font-semibold tracking-tight text-foreground">{nothingNew ? t('settings.laragon.nothingNewTitle') : title}</h1>
      </Rise>
      {children && <Rise className="mt-3 w-full">{children}</Rise>}
      {!onOpen && (
        <Rise className="flex w-full justify-center">
          <OnboardAutoRegister />
        </Rise>
      )}
      <Rise className="mt-7 flex flex-wrap items-center justify-center gap-3">
        {onOpen && (
          <Button variant={openSecond ? 'outline' : 'primary'} onClick={onOpen} className="px-6">
            <Icon name="external" size={15} />
            {t('ux2.onboarding.openSite')}
          </Button>
        )}
        <Button variant={onOpen ? 'outline' : 'primary'} onClick={onDone} className="px-6">
          {t('ux2.onboarding.done')}
        </Button>
      </Rise>
      <Rise className={cn('flex flex-wrap items-center justify-center gap-x-5 gap-y-1', onOpen ? 'mt-3' : 'mt-8')}>
        {onTour && (
          <Button variant="link" size="sm" onClick={onTour}>
            {t('ux2.onboarding.takeTour')}
          </Button>
        )}
        {!onOpen && (
          <>
            <Button variant="link" size="sm" onClick={() => void envkit.shell.openExternal(ENVKIT_GITHUB_URL)}>
              <Icon name="star" size={14} />
              {t('ux2.onboarding.starGithub')}
            </Button>
            <Button variant="link" size="sm" onClick={() => void envkit.shell.openExternal(ENVKIT_DISCORD_URL)}>
              <Icon name="discord" size={14} />
              {t('ux2.onboarding.joinDiscord')}
            </Button>
          </>
        )}
      </Rise>
    </div>
  );
}

/**
 * The first-run choice for Settings → Startup → "Auto-register projects folder"
 * (`general.auto_park`): off unless ticked here (a new install's engine writes `false`).
 * Saved on change, so closing the wizard keeps what was picked. A reopened wizard shows
 * the current value. First-run only, so no NewDot.
 */
function OnboardAutoRegister() {
  const { t } = useTranslation();
  const toast = useToast();
  const { config, status, refresh } = useStore();
  const saved = config?.general?.auto_park === true;
  const [on, setOn] = useState(saved);
  const [busy, setBusy] = useState(false);
  useEffect(() => setOn(saved), [saved]);
  const change = async (next: boolean) => {
    setOn(next);
    setBusy(true);
    try {
      await envkit.settings.save({ general: { auto_park: next } });
      await refresh();
    } catch (e) {
      setOn(!next);
      toast.error(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="mt-5 w-full max-w-md rounded-lg border border-border/60 bg-background/40 px-3 py-2.5 text-start">
      <label className="flex cursor-pointer items-start gap-2.5 text-sm text-foreground">
        <Checkbox
          className="mt-0.5"
          checked={on}
          disabled={busy}
          aria-describedby="onboard-auto-register-hint"
          onChange={(e) => void change(e.target.checked)}
        />
        <span>{t('settings.startup.autoParkOnboard')}</span>
      </label>
      <p id="onboard-auto-register-hint" className="mt-1 ps-6.5 text-xs text-text-muted">
        <bdi>{t('settings.startup.autoParkOnboardHint', { dir: status?.projectsDir ?? '…' })}</bdi>
      </p>
    </div>
  );
}

/**
 * First-run welcome (shown once). Goal first: "What will you build?" decides the
 * install list, then a first site when the goal can make one. "Coming from another
 * app?" branches to the in-app detect→confirm→import wizards and backup restore.
 * Every road finishes on a centered success screen.
 */
/** Thin determinate bar for an in-progress onboarding install (real download %). */
function OnboardInstallBar({ percent, message }: { percent?: number; message?: string }) {
  return (
    <div className="flex flex-col gap-1">
      <ProgressBar percent={Math.round(percent ?? 0)} />
      {message && (
        <span className="truncate text-2xs text-text-secondary" aria-live="polite">
          {message}
        </span>
      )}
    </div>
  );
}

/** The commands a new terminal now answers, so the next step is obvious. */
function OnboardPathHint({ commands }: { commands: string[] }) {
  const { t } = useTranslation();
  if (commands.length === 0) return null;
  return (
    <p className="mt-3 flex flex-wrap items-center justify-center gap-1.5 text-xs text-text-secondary">
      {t('ux2.onboarding.pathHint')}
      {commands.map((command) => (
        <code
          key={command}
          dir="ltr"
          className="rounded bg-surface-raised px-1.5 py-0.5 font-mono text-2xs text-foreground ring-1 ring-inset ring-border"
        >
          {command}
        </code>
      ))}
    </p>
  );
}

function FirstRunOnboarding() {
  const navigate = useNavigate();
  const toast = useToast();
  const { t, i18n } = useTranslation();
  const toolLabel = (tdef: ToolDef) => (tdef.labelKey ? t(tdef.labelKey) : tdef.label);
  // Live install progress (download %) per service, driven by the multi-threaded
  // downloader's onInstallProgress events — same source the Services page uses.
  const { installProgress, status, config, refresh } = useStore();
  const siteTld = config?.general?.tld ?? 'test';
  const [show, setShow] = useState(() => {
    try {
      return localStorage.getItem(ONBOARDED_KEY) !== '1';
    } catch {
      return false;
    }
  });
  const [step, setStep] = useState<OnboardStep>('goal');
  // Which road reached the success step (onboarding.done); Laragon/Herd are read
  // off the step itself, so this only tells "fresh" from "backup".
  const successPath = useRef<OnboardingPath>('fresh');
  const [projectOver, setProjectOver] = useState(false);
  const [goals, setGoals] = useState<Set<OnboardingGoal>>(new Set());
  const [allGoals, setAllGoals] = useState(false);
  const goalGrid = useRef<HTMLDivElement>(null);
  // "I have a project on this computer": what its folder needs. The install list shows that
  // instead of the goals' items, and the project itself is the first site.
  const [project, setProject] = useState<ProjectInspection | null>(null);
  const [projectBusy, setProjectBusy] = useState(false);
  // Runtimes ticked on the install list (Rust/Go, Just the tools).
  const [picked, setPicked] = useState<Set<OnboardToolId>>(new Set());
  // Node/Python only use a web server for https://myapp.test, so it can come off the list.
  const [webRemoved, setWebRemoved] = useState(false);
  // Items unticked on the list (Laravel's MySQL, for someone who runs their own server).
  const [removedTools, setRemovedTools] = useState<Set<OnboardToolId>>(new Set());
  const [webServer, setWebServer] = useState<OnboardWebServerId>(() =>
    defaultWebServer(ONBOARD_WEB_SERVER_IDS, new Set(), undefined),
  );
  const webServerChosen = useRef(false);
  // The web server an import is installing first (they all need one).
  const [importWebServer, setImportWebServer] = useState<OnboardWebServerId | null>(null);
  // Goals already reported, so going Back and on again doesn't count them twice.
  const trackedGoals = useRef(new Set<OnboardingGoal>());
  // Opened again from the Dashboard: the first run's tour has had its turn.
  const reopened = useRef(false);
  const [toolErrors, setToolErrors] = useState<Record<string, string>>({});
  // Cancel during the installs (see cancelInstalls).
  const cancelled = useRef(false);
  const [cancelling, setCancelling] = useState(false);
  const [rustNeedsClt, setRustNeedsClt] = useState(false);
  // Environment Path candidates the wizard has put on PATH.
  const [pathIds, setPathIds] = useState<string[]>([]);
  const [toolState, setToolState] = useState<Record<string, ToolState>>({});
  // Available + chosen version per bundled-service tool (so it's not auto-latest).
  const [toolVersions, setToolVersions] = useState<Record<string, string[]>>({});
  const [pickedVersion, setPickedVersion] = useState<Record<string, string>>({});
  // The PHP in pickedVersion is the user's own choice, not the one the project's needs filled in.
  const phpChosen = useRef(false);
  // Modal focus management: the dialog container + the current step's heading, used
  // to move focus on open / step change and to keep Tab trapped inside the wizard.
  const dialogRef = useRef<HTMLDivElement>(null);
  const headingRef = useRef<HTMLHeadingElement>(null);
  const lastStepIndex = useRef(0);
  const stepDir = useRef(1);

  // First-site step state (fresh path): the picked starter, the create/error
  // phase, the live progress line and — once made — the site itself.
  const [siteChoice, setSiteChoice] = useState<FirstSiteStarter | null>(null);
  const [sitePhase, setSitePhase] = useState<SitePhase>('choose');
  const [siteCreatingName, setSiteCreatingName] = useState('');
  const [siteProgress, setSiteProgress] = useState('');
  const [siteError, setSiteError] = useState<{ kind: FirstSiteErrorKind; detail: string; project?: boolean } | null>(null);
  const [siteFixing, setSiteFixing] = useState(false);
  const [pageFix, setPageFix] = useState<'folder' | 'page' | null>(null);
  // The program on the web port, for the error's two ways on: close it, or another port.
  const heldPort = siteError?.kind === 'port' ? portConflict(siteError.detail) : null;
  const [servicePorts, setServicePorts] = useState<ServicePorts | null>(null);
  useEffect(() => {
    if (siteError?.kind === 'port') void envkit.ports.get().then(setServicePorts).catch(() => setServicePorts({} as ServicePorts));
  }, [siteError]);
  const portHolder = usePortHolder(servicePorts && heldPort ? heldPort.port : null, (heldPort && serviceOnPort(heldPort.port, servicePorts)) ?? webServer);
  // The message names it already; the engine's answer takes a moment.
  const heldApp = portHolder?.app ?? heldPort?.holder ?? null;
  // EnvKit's own server left from an earlier run: nobody else's program, so one button ends it.
  const ownLeftover = siteError?.kind === 'port' && (!heldPort || portHolder?.keep === 'envkit');
  // The install step's own Continue, for the button that installs everything (null: stay).
  const afterInstall = useRef<(() => void) | null>(null);
  // The Dashboard's start card opens the wizard with a folder, the folder picker or the import list.
  const [openWith, setOpenWith] = useState<OpenOnboardingWith | null>(null);
  const openWhenReady = useRef(false);
  const openReadyRef = useRef<(() => Promise<void>) | null>(null);
  const [downloadSizes, setDownloadSizes] = useState<Record<string, number | null>>({});
  const openProjectRef = useRef<((folder?: string) => void) | null>(null);
  const [siteCancelling, setSiteCancelling] = useState(false);
  // The running create takes an opId (Laravel / Node) and so can be cancelled.
  const [siteCancellable, setSiteCancellable] = useState(false);
  /** Installed from this wizard, so its row stays and turns Ready. */
  const installedHere = useRef(new Set<string>());
  const [createdSite, setCreatedSite] = useState<CreatedSite | null>(null);
  const createdSiteName = useRef<string | null>(null);
  createdSiteName.current = createdSite?.name ?? null;
  const lastSiteAttempt = useRef<FirstSiteAttempt | null>(null);
  // The name the last FAILED attempt tried: the engine registers a site before
  // its apply/hosts/cert steps, so that name may now be a real site to reuse.
  const lastSiteFailure = useRef<FirstSiteFailure | null>(null);
  const siteOpId = useRef<string | null>(null);

  // Backup restore ("Import a backup"): installs its services, so it can take minutes.
  const [backupBusy, setBackupBusy] = useState(false);
  const [backupProgress, setBackupProgress] = useState('');
  const [backupResult, setBackupResult] = useState<ConfigImportSummary | null>(null);

  // Laragon wizard state.
  const [laraPhase, setLaraPhase] = useState<LaragonPhase>('detect');
  const [laraInfo, setLaraInfo] = useState<LaragonDetected | null>(null);
  const [laraRoot, setLaraRoot] = useState('C:\\laragon');
  const [laraProjects, setLaraProjects] = useState('');
  const [importDbs, setImportDbs] = useState(true);
  const [progress, setProgress] = useState('');
  const [importResult, setImportResult] = useState<MigrateOutcome | null>(null);

  // Herd wizard state (Windows + macOS).
  const [herdPhase, setHerdPhase] = useState<HerdPhase>('detect');
  const [herdInfo, setHerdInfo] = useState<HerdDetected | null>(null);
  const [herdResult, setHerdResult] = useState<HerdMigrateOutcome | null>(null);

  // XAMPP wizard state (Windows).
  const [xamppPhase, setXamppPhase] = useState<XamppPhase>('detect');
  const [xamppInfo, setXamppInfo] = useState<XamppDetected | null>(null);
  const [xamppRoot, setXamppRoot] = useState('');
  const [xamppDbs, setXamppDbs] = useState(true);
  const [xamppResult, setXamppResult] = useState<XamppMigrateOutcome | null>(null);

  // WampServer wizard state (Windows).
  const [wampPhase, setWampPhase] = useState<WampPhase>('detect');
  const [wampInfo, setWampInfo] = useState<WampDetected | null>(null);
  const [wampRoot, setWampRoot] = useState('');
  const [wampDbs, setWampDbs] = useState(true);
  const [wampResult, setWampResult] = useState<WampMigrateOutcome | null>(null);

  const plan = project
    ? projectPlan(project.needs, removedTools)
    : onboardingPlan(goals, { picked, removed: removedTools, webRemoved });
  const webDef = webToolDef(webServer);
  // What the primary button installs: the web server, then the plan's items.
  const requiredTools: ToolDef[] = [
    ...(plan.web.included ? [webDef] : []),
    ...plan.selected.map((id) => ONBOARD_TOOLS[id]),
  ].filter((tdef) => toolState[tdef.id] !== 'unavailable');
  // The rows of the list: that, plus what can still be ticked.
  const listTools: ToolDef[] = [
    ...(plan.web.included ? [webDef] : []),
    ...[...new Set<OnboardToolId>([...plan.selected, ...plan.removable, ...plan.pickable])].map((id) => ONBOARD_TOOLS[id]),
  ];
  const webServerReady = plan.web.included && toolState[webServer] === 'installed';

  // True while any install/import is in flight — Back, Skip and Esc are blocked
  // then so a download isn't abandoned by a stray click or keypress.
  const installingNow =
    importWebServer !== null ||
    backupBusy ||
    (step === 'site' && sitePhase === 'creating') ||
    laraPhase === 'importing' ||
    herdPhase === 'importing' ||
    xamppPhase === 'importing' ||
    wampPhase === 'importing' ||
    Object.values(toolState).some((s) => s === 'installing');

  // Move focus into the dialog on open and on every step change, so screen-reader
  // users hear the new step's heading and keyboard focus starts inside the modal.
  useEffect(() => {
    if (!show) return;
    const id = requestAnimationFrame(() => {
      (headingRef.current ?? dialogRef.current)?.focus();
    });
    return () => cancelAnimationFrame(id);
    // sitePhase: the first-site step swaps its whole body (choose → creating →
    // error), so focus returns to the heading instead of a removed button.
  }, [show, step, sitePhase]);

  useEffect(() => {
    if (show) track('onboarding.step', { step });
  }, [show, step]);

  useEffect(() => {
    const onOpen = (e: Event) => {
      reopened.current = true;
      const open = (e as CustomEvent<OpenOnboardingWith | undefined>).detail ?? null;
      setStep(open?.import ? 'import' : 'goal');
      setOpenWith(open);
      setShow(true);
    };
    window.addEventListener(OPEN_ONBOARDING_EVENT, onOpen);
    return () => window.removeEventListener(OPEN_ONBOARDING_EVENT, onOpen);
  }, []);

  useEffect(() => {
    if (!show || !openWith?.project) return;
    setOpenWith(null);
    openProjectRef.current?.(openWith.project === true ? undefined : openWith.project);
  }, [show, openWith]);

  useEffect(() => {
    if (!openWhenReady.current || step !== 'install' || !project || Object.keys(toolState).length === 0) return;
    openWhenReady.current = false;
    if (requiredTools.length > 0 && requiredTools.every((tdef) => toolState[tdef.id] === 'installed')) void openReadyRef.current?.();
    // Once per chosen folder, when its tools have been looked up.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [toolState, step, project]);

  // How big each download is, as soon as it is known (never waited for).
  const sizeItems = envkit.services.downloadSizes && show && step === 'install'
    ? requiredTools.flatMap((tdef) =>
        tdef.kind === 'service' && toolState[tdef.id] === 'missing' && pickedVersion[tdef.id]
          ? [{ id: tdef.serviceId, version: pickedVersion[tdef.id] }]
          : [],
      )
    : [];
  const sizeKey = JSON.stringify(sizeItems.filter((i) => !(`${i.id}@${i.version}` in downloadSizes)));
  useEffect(() => {
    const items = JSON.parse(sizeKey) as { id: string; version: string }[];
    if (items.length === 0) return;
    let live = true;
    envkit.services
      .downloadSizes?.(items)
      .then((sizes) => {
        if (live) setDownloadSizes((prev) => ({ ...prev, ...Object.fromEntries(items.map((i) => [`${i.id}@${i.version}`, sizes[i.id] ?? null])) }));
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [sizeKey]);
  const downloadSize = (tdef: ToolDef) => {
    const bytes = tdef.kind === 'service' ? downloadSizes[`${tdef.serviceId}@${pickedVersion[tdef.id]}`] : null;
    return bytes ? formatBytes(bytes) : '';
  };

  afterInstall.current = null;
  if (!show) return null;

  const done = (route?: string) => {
    track('onboarding.done', {
      path: step === 'laragon' || step === 'herd' || step === 'xampp' || step === 'wamp' ? step : successPath.current,
      // `stacks` is the prop's name since before goals; the backend stores it as sent.
      stacks: goals.size,
    });
    try {
      localStorage.setItem(ONBOARDED_KEY, '1');
    } catch {
      // ignore
    }
    // Everything is new to a new user: the site page doesn't announce one tab on top.
    if (!reopened.current) recordFeatureSeen('feat-tab-debug');
    setShow(false);
    if (route) navigate(route);
  };

  // The visible way out of steps 1 and 2: lands on the Dashboard, which says what's next.
  const skipOnboarding = (from: OnboardingSkipStep) => {
    track('onboarding.skip', { step: from });
    try {
      localStorage.setItem(ONBOARDED_KEY, '1');
    } catch {
      // ignore
    }
    setShow(false);
    navigate('/');
  };

  // Esc closes the wizard — required so the focus trap isn't a keyboard trap
  // (WCAG 2.1.2). Blocked mid-install so a download isn't abandoned by a keypress.
  // It closes the wizard for this session only: setup is NOT marked done (one stray key on the
  // first screen used to hide the wizard for good), so it comes back at the next launch until
  // the user finishes it or picks "Skip".
  const dismissOnboarding = () => {
    track('onboarding.dismiss', { step });
    setShow(false);
  };

  // Keep Tab within the dialog (focus trap) and let Esc dismiss it.
  const onDialogKeyDown = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (e.key === 'Escape' && !installingNow) {
      dismissOnboarding();
      return;
    }
    if (e.key !== 'Tab' || !dialogRef.current) return;
    const focusables = Array.from(
      dialogRef.current.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((el) => el.offsetParent !== null);
    if (focusables.length === 0) return;
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    if (e.shiftKey && document.activeElement === first) {
      e.preventDefault();
      last.focus();
    } else if (!e.shiftKey && document.activeElement === last) {
      e.preventDefault();
      first.focus();
    }
  };

  const toggleGoal = (id: OnboardingGoal) =>
    setGoals((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const togglePicked = (id: OnboardToolId) =>
    (plan.removable.includes(id) ? setRemovedTools : setPicked)((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  // Read what is installed, for every item any goal could list and every web server,
  // so changing the list later needs no second look.
  const loadToolStatus = async (forProject?: ProjectInspection) => {
    const next: Record<string, ToolState> = {};
    const versions: Record<string, string[]> = {};
    const preferred: Record<string, string> = {};
    const defs: ToolDef[] = [...Object.values(ONBOARD_TOOLS), ...ONBOARD_WEB_SERVER_IDS.map(webToolDef)];
    try {
      const catalog = (await envkit.services.catalog()) as OnboardCatalogEntry[];
      for (const tdef of defs) {
        if (tdef.kind === 'service') {
          const entry = catalog.find((c) => c.id === tdef.serviceId);
          const vs = (entry?.versions ?? []).map((v) => v.version);
          // An installed PHP the project can't run on is as good as none.
          const fits = forProject?.needs.find((n) => n.id === tdef.id)?.installed !== false;
          next[tdef.id] = entry?.installed && fits ? 'installed' : vs.length ? 'missing' : 'unavailable';
          // Python: if not bundled, auto-detect a system interpreter on PATH so
          // users who already have Python don't have to re-download it.
          if (tdef.serviceId === 'python' && next[tdef.id] !== 'installed') {
            try {
              if ((await envkit.python.status()).installed) next[tdef.id] = 'installed';
            } catch {
              // detection best-effort; keep what the catalog said
            }
          }
          if (vs.length && next[tdef.id] !== 'installed') {
            versions[tdef.id] = vs;
            preferred[tdef.id] = entry?.latestVersion ?? vs[0];
          }
        } else if (tdef.kind === 'composer') {
          next[tdef.id] = (await envkit.composer.status()).installed ? 'installed' : 'missing';
        } else {
          // Linux: no Install (EnvKit can't install Git there); the row names the package manager.
          next[tdef.id] = gitToolState((await envkit.git.status()).installed, envkit.platform);
        }
      }
      if (!webServerChosen.current) {
        const installed = new Set(catalog.filter((c) => c.installed).map((c) => c.id));
        setWebServer(defaultWebServer(ONBOARD_WEB_SERVER_IDS, installed, config?.general?.web_server));
      }
    } catch {
      for (const tdef of defs) next[tdef.id] ??= 'missing';
    }
    setToolState(next);
    setToolVersions(versions);
    setPickedVersion((prev) => ({ ...preferred, ...prev }));
  };

  const chooseProject = async (dropped?: string) => {
    try {
      const folder = dropped ?? (await envkit.dialog.pickDirectory());
      if (!folder) return;
      setProjectBusy(true);
      const found = await envkit.sitesActions.inspectProject?.(folder);
      if (!found) return;
      if (found.empty) {
        toast.info(t('ux2.onboarding.projectEmpty'));
        return;
      }
      track('onboarding.goal', { goal: 'project' });
      successPath.current = 'fresh';
      setRemovedTools(new Set());
      setToolState({});
      // The project's PHP when the default doesn't fit it.
      phpChosen.current = false;
      setPickedVersion(Object.fromEntries(found.needs.filter((n) => n.version).map((n) => [n.id, n.version!])));
      setProject(found);
      // Nothing to install = nothing left to ask. A folder with no page in it still gets a look first.
      openWhenReady.current = found.page === true;
      setStep('install');
      void loadToolStatus(found);
    } catch (e) {
      const file = droppedFileName(e);
      if (file) toast.info(t('ux2.onboarding.projectFile', { name: file }));
      else toast.error(prettifyError(e));
    } finally {
      setProjectBusy(false);
    }
  };

  openProjectRef.current = (folder) => void chooseProject(folder);

  const continueFromGoals = () => {
    if (project) {
      setPickedVersion({});
      setRemovedTools(new Set());
    }
    setProject(null);
    for (const goal of goals) {
      if (trackedGoals.current.has(goal)) continue;
      trackedGoals.current.add(goal);
      track('onboarding.goal', { goal });
    }
    successPath.current = 'fresh';
    setStep('install');
    void loadToolStatus();
  };

  // Tick what was installed in Environment Path. Only ever adds; a failure doesn't
  // undo the install, so it is a message and the wizard moves on.
  const addToolsToPath = async (ids: string[]) => {
    if (ids.length === 0) return;
    try {
      const { onPath } = await envkit.env.addToPath(ids);
      setPathIds((prev) => [...new Set([...prev, ...onPath])]);
    } catch (e) {
      toast.error(prettifyError(e));
    }
  };

  // Cancel: ends the running download (services only: the engine has no cancel for Composer and
  // Git) and leaves the rest of the list for later. A cancelled item is simply not installed yet.
  const cancelInstalls = async () => {
    cancelled.current = true;
    setCancelling(true);
    const running = requiredTools.find((tdef) => toolState[tdef.id] === 'installing');
    if (running?.kind !== 'service') return;
    await envkit.services.cancelInstall(running.serviceId).catch((e: unknown) => toast.error(prettifyError(e)));
  };

  const installTool = async (tdef: ToolDef): Promise<boolean> => {
    cancelled.current = false;
    setToolState((prev) => ({ ...prev, [tdef.id]: 'installing' }));
    setToolErrors(({ [tdef.id]: _cleared, ...rest }) => rest);
    const isWebServer = (ONBOARD_WEB_SERVER_IDS as string[]).includes(tdef.id);
    try {
      if (tdef.kind === 'service') {
        const catalog = (await envkit.services.catalog()) as OnboardCatalogEntry[];
        const entry = catalog.find((c) => c.id === tdef.serviceId);
        const fits = project?.needs.find((n) => n.id === tdef.id)?.installed !== false;
        if (!entry?.installed || !fits) {
          const version = pickedVersion[tdef.id] || entry?.latestVersion || entry?.versions[0]?.version || '';
          if (!version) throw new Error(t('ux2.onboarding.noInstallableVersion', { name: toolLabel(tdef) }));
          await envkit.services.install(tdef.serviceId, version);
          // A stopped install ends without an error: ask whether it got there first.
          if (cancelled.current) {
            const now = (await envkit.services.catalog()) as OnboardCatalogEntry[];
            if (!now.find((c) => c.id === tdef.serviceId)?.installed) {
              setToolState((prev) => ({ ...prev, [tdef.id]: 'missing' }));
              return false;
            }
          }
        }
      } else if (tdef.kind === 'composer') {
        await envkit.composer.install();
      } else {
        await envkit.git.install();
      }
      // Only one web server can run (each binds :80/:443), so the one installed becomes active.
      if (isWebServer) await envkit.setWebServer(tdef.id as OnboardWebServerId);
      else await addToolsToPath(toolPathIds([tdef.id as OnboardToolId]));
      if (tdef.id === 'rust') {
        const info = await envkit.runtimeTool.info('rust').catch(() => null);
        setRustNeedsClt(info?.missing === 'xcode-clt');
      }
      installedHere.current.add(tdef.id);
      setToolState((prev) => ({ ...prev, [tdef.id]: 'installed' }));
      return true;
    } catch (e) {
      const message = prettifyError(e);
      setToolState((prev) => ({ ...prev, [tdef.id]: 'missing' }));
      // The store says it stopped; the row goes back to "Not installed" with no error on it.
      if (cancelled.current && /cancel/i.test(e instanceof Error ? e.message : String(e))) return false;
      setToolErrors((prev) => ({ ...prev, [tdef.id]: message }));
      toast.error(message);
      return false;
    } finally {
      setCancelling(false);
    }
  };

  const installAllMissing = async () => {
    // A failed item stays on the list with its error and Retry; the rest still install.
    let ok = true;
    cancelled.current = false;
    for (const tdef of requiredTools) {
      if (cancelled.current) break;
      if (toolState[tdef.id] !== 'installed') ok = (await installTool(tdef)) && ok;
    }
    return ok && !cancelled.current;
  };

  /** The project's one button: install what is missing, then link the folder and open it. */
  const installAndOpenProject = async () => {
    if (!project) return;
    if (!(await installAllMissing())) return;
    await openProject(plan.selected);
  };

  const openProject = async (installed: readonly OnboardToolId[]) => {
    if (!project) return;
    try {
      await envkit.setWebServer(webServer);
    } catch (e) {
      toast.error(prettifyError(e));
      return;
    }
    await addToolsToPath(toolPathIds(installed));
    setStep('site');
    await createFirstSite({ kind: 'link', folder: project.path });
  };

  openReadyRef.current = () => openProject(plan.selected);

  if (step === 'install' && !project && !rustNeedsClt) afterInstall.current = () => void finishInstallStep();
  /** Everything on the list, then on to the site: nothing is left to decide here. */
  const installAllAndContinue = async () => {
    if (!(await installAllMissing())) return;
    // Long enough to see the last one turn Ready.
    await new Promise((r) => setTimeout(r, 700));
    afterInstall.current?.();
  };

  const anyInstalling = Object.values(toolState).some((s) => s === 'installing');

  // Starters the chosen goals offer, given what the install step left in place.
  const siteOptions = firstSiteOptions(goals, {
    php: toolState.php === 'installed',
    composer: toolState.composer === 'installed',
    mysql: toolState.mysql === 'installed',
    node: toolState.nodejs === 'installed',
  });
  const siteStarter: FirstSiteStarter | null =
    siteChoice && siteOptions.some((o) => o.id === siteChoice) ? siteChoice : (siteOptions[0]?.id ?? null);
  const takenSiteNames = (status?.sites ?? []).map((s) => s.name);
  // Same slug + TLD rules as the engine (shared/site-hostname.ts).
  const sitePreviewHost = siteStarter
    ? siteHostnameFor(pickFreeSiteName(firstSiteBaseName(siteStarter), takenSiteNames), siteTld)
    : '';
  // The folder's own name is the site's name, as in planFirstSiteAttempt.
  const projectName = project ? siteNameFromFolder(project.path) : null;
  const projectHost = projectName ? siteHostnameFor(projectName, siteTld) : undefined;
  // Windows and macOS (APFS default) folders are case-insensitive.
  const caseInsensitivePaths = envkit.platform === 'win32' || envkit.platform === 'darwin';

  const goToSite = () => {
    setSiteChoice(null);
    setSitePhase('choose');
    setSiteError(null);
    setStep('site');
  };

  // Leaves the list: what is on it and already installed still has to be active and
  // on PATH (a web server or a runtime found installed never went through installTool).
  const finishInstallStep = async () => {
    if (webServerReady) {
      try {
        await envkit.setWebServer(webServer);
      } catch (e) {
        toast.error(prettifyError(e));
        return;
      }
    }
    await addToolsToPath(toolPathIds(plan.selected.filter((id) => toolState[id] === 'installed')));
    if (showFirstSiteStep(goals, webServerReady)) goToSite();
    else setStep('success');
  };

  // Make one site through the SAME engine paths the Sites page uses, tagged
  // `source: 'onboarding'` for site.create. A name clash on a fresh starter (a
  // leftover hello/ folder) moves on to hello-2, hello-3… (createFirstSite).
  const createOneSite = async (
    attempt: FirstSiteAttempt,
    name: string,
  ): Promise<{ sites: unknown } | 'cancelled'> => {
    const meta = { source: 'onboarding' } as const;
    if (attempt.kind === 'link') return envkit.sitesActions.linkExisting(attempt.folder, name, meta);
    const { starter } = attempt;
    if (starter === 'php' || starter === 'html') {
      return envkit.sitesActions.createEmpty(name, { ...meta, starter });
    }
    const opId = crypto.randomUUID();
    siteOpId.current = opId;
    setSiteCancellable(true);
    const res =
      starter === 'laravel'
        ? await envkit.sitesActions.createLaravel(name, undefined, undefined, opId, meta)
        : starter === 'wordpress'
          ? await envkit.sitesActions.createWordPress(name, {}, undefined, opId, meta)
          : await envkit.sitesActions.createNode(name, starter, undefined, opId, meta);
    return res.cancelled ? 'cancelled' : res;
  };

  // A project fresh from Git has no vendor/ or .env yet and would open on an error page: the
  // same Prepare the site's page offers. Only one that never had a .env, on a database that
  // isn't there yet, also gets the .env settings and its tables; anything already set up keeps both.
  const prepareLinked = async (name: string) => {
    // The project's own PHP, when the default one doesn't fit it.
    if (project?.needs.some((n) => n.id === 'php' && n.version)) {
      const version = pickedVersion.php || project.needs.find((n) => n.id === 'php')?.version;
      // Its .php-version already decided, unless the user picked one here.
      const decided = !phpChosen.current && (await envkit.sitesActions.phpFile(name).catch(() => null))?.same;
      if (version && !decided) await envkit.sitesActions.setPhpVersion(name, version);
    }
    if (project?.framework === 'hyde' && project.composerInstall) {
      await envkit.sitesActions.prepareHyde?.(name);
      return;
    }
    if (project && ['nextjs', 'nuxtjs', 'vite', 'angular', 'node'].includes(project.framework)) {
      await envkit.sitesActions.prepareNode?.(name);
      return;
    }
    if (project?.framework !== 'laravel') return;
    await prepareLaravel(name);
    // Its pages can work without built assets, so a failed build is told, not fatal.
    await envkit.sitesActions.prepareNode?.(name).catch((e) => toast.error(prettifyError(e)));
  };

  const prepareLaravel = async (name: string) => {
    const plan = await envkit.sitesActions.laravelPreparePlan?.(name);
    if (!plan || !plan.laravel || !(plan.composerInstall || !plan.envExists)) return;
    const { connection, exists, installed } = plan.database;
    const fresh = !plan.envExists;
    const migrate = fresh && exists !== true && (connection === 'sqlite' || installed === true);
    await envkit.sitesActions.laravelPrepare?.(name, { setEnv: fresh, migrate });
  };

  const finishFirstSite = async (name: string, sites: unknown) => {
    // Onboarding installs the stack but nothing starts it, and creating a site only
    // reloads services that already run — so the first site opened on a stopped
    // nginx/PHP under "Your site is live" (Windows Server 2022 run, 2026-10-18).
    // Start every installed & enabled service first, as the Start all button does;
    // a failed start still shows on the dashboard.
    const started = await envkit.start().catch(() => null);
    // Without its web server the site is not live: another program on the port answers
    // instead, and the wizard still said "Your site is live" and opened that.
    const failure = webServerStartFailure(started, ONBOARD_WEB_SERVER_IDS);
    if (failure) throw new Error(failure);
    await refresh().catch(() => {});
    const site = (Array.isArray(sites) ? (sites as Site[]) : []).find((s) => s.name === name);
    // The engine's hostname is the truth; the shared slug rules are only a fallback.
    const hostname = site?.hostname || siteHostnameFor(name, siteTld);
    const url = site?.url ?? httpsUrl(hostname, configHttpsPort(config));
    let trusted = true;
    try {
      trusted = (await envkit.ssl.status()).trusted;
    } catch {
      // unknown — assume trusted rather than nag
    }
    const framework = site?.framework ?? 'generic';
    // The web server running says nothing about the project itself: ask for its first page.
    setSiteProgress(t('ux2.onboarding.checkingSite'));
    // Not asked (an engine without the check) is null; a check that failed is not a page.
    const check =
      (await envkit.sitesActions.check?.(name).catch((e): SiteCheck => ({ state: 'error', status: 0, reason: null, error: prettifyError(e) }))) ?? null;
    setCreatedSite({ name, hostname, url, framework, trusted, check });
    noteRecentSite(name);
    // Open it right away when the browser will accept the certificate; an
    // untrusted CA would greet the user with a warning page instead, so the
    // success screen offers "Trust certificate" first.
    if (trusted && (!check || check.state === 'ok')) {
      trackSiteOpen(framework, url);
      void envkit.shell.openExternal(url).catch(() => {});
    }
    setStep('success');
  };

  const createFirstSite = async (attempt: FirstSiteAttempt) => {
    lastSiteAttempt.current = attempt;
    setSiteError(null);
    setSiteProgress('');
    setSiteCancelling(false);
    // Picked below, after a fresh site list.
    setSiteCreatingName('');
    setSitePhase('creating');
    const off = envkit.site.onCreateProgress((p) => setSiteProgress(p.message.replace(/^\[step:[a-z]+\]\s?/, '')));
    // The name currently being worked on — recorded on failure so the next try
    // (Retry, or the same starter again) reuses a site the engine already registered.
    let currentName = '';
    // The site itself is there; what failed is getting the project running.
    let preparing = false;
    try {
      // A FRESH site list (the store snapshot can predate the failed attempt).
      let sites: Site[] = [];
      try {
        const fresh = await envkit.sites();
        sites = Array.isArray(fresh) ? (fresh as Site[]) : (status?.sites ?? []);
      } catch {
        sites = status?.sites ?? [];
      }
      void refresh().catch(() => {});
      const plan = planFirstSiteAttempt(attempt, sites, {
        failed: lastSiteFailure.current,
        caseInsensitivePaths,
      });
      if (plan.action === 'existing') {
        currentName = plan.name;
        setSiteCreatingName(plan.name);
        const res = plan.reprovision ? await envkit.sitesActions.reprovision(plan.name) : { sites };
        preparing = attempt.kind === 'link';
        if (preparing) await prepareLinked(plan.name);
        preparing = false;
        lastSiteFailure.current = null;
        await finishFirstSite(plan.name, res.sites);
        return;
      }
      const taken = new Set(sites.map((s) => s.name));
      for (let tries = 0; ; tries += 1) {
        const name = plan.autoRename ? pickFreeSiteName(plan.base, taken) : plan.base;
        currentName = name;
        setSiteCreatingName(name);
        try {
          const res = await createOneSite(attempt, name);
          if (res === 'cancelled') {
            // A cancel rolls the site back in the engine — nothing to reuse.
            lastSiteFailure.current = null;
            setSitePhase('choose');
            return;
          }
          preparing = attempt.kind === 'link';
          if (preparing) await prepareLinked(name);
          preparing = false;
          lastSiteFailure.current = null;
          await finishFirstSite(name, res.sites);
          return;
        } catch (e) {
          const raw = e instanceof Error ? e.message : String(e);
          if (shouldRenameAfterError(plan, classifyFirstSiteError(raw), tries)) {
            taken.add(name);
            continue;
          }
          throw e;
        }
      }
    } catch (e) {
      if (currentName) lastSiteFailure.current = { attempt, name: currentName, preparing };
      const raw = e instanceof Error ? e.message : String(e);
      const kind = classifyFirstSiteError(raw);
      // The class only — never the message (it can carry paths and names).
      track('site.create_failed', { reason: firstSiteFailCode(raw), source: 'onboarding' });
      // The project's own output can name any port or server: none of those fixes apply to it.
      const projectFailed = preparing && kind !== 'runtime' && kind !== 'network';
      setSiteError({ kind: projectFailed ? 'unknown' : kind, detail: prettifyError(e), project: projectFailed });
      setSitePhase('error');
    } finally {
      off();
      siteOpId.current = null;
      setSiteCancellable(false);
    }
  };

  const linkFirstSiteFolder = async () => {
    try {
      const folder = await envkit.dialog.pickDirectory();
      if (folder) await createFirstSite({ kind: 'link', folder });
    } catch (e) {
      toast.error(prettifyError(e));
    }
  };

  const cancelFirstSite = () => {
    const opId = siteOpId.current;
    if (!opId || siteCancelling) return;
    setSiteCancelling(true);
    envkit.sitesActions
      .cancelCreate(opId)
      .then((accepted) => {
        if (!accepted) setSiteCancelling(false);
      })
      .catch(() => setSiteCancelling(false));
  };

  // In-wizard fixes for the two failures EnvKit can repair itself.
  const trustCert = async () => {
    setSiteFixing(true);
    try {
      const res = await envkit.ssl.trust();
      if (res.ok) {
        toast.success(t('ux2.onboarding.fixApplied'));
        setCreatedSite((prev) => (prev ? { ...prev, trusted: true } : prev));
        // What was waiting for the certificate.
        openCreatedSite();
      } else toast.error(res.message ? prettifyError(res.message) : t('ux2.onboarding.errCertTitle'));
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setSiteFixing(false);
    }
  };

  // The web port: close the program that has it, or move the web server, then go on by itself.
  const freePort = async (how: 'close' | 'move') => {
    if (!heldPort || !portHolder || !lastSiteAttempt.current) return;
    setSiteFixing(true);
    try {
      if (how === 'close') await envkit.ports.close?.(heldPort.port, portHolder.exe ?? '', portHolder.pid);
      else if (portHolder.other) await envkit.ports.set(portHolder.other.patch);
    } catch (e) {
      rereadPortHolders();
      toast.error(prettifyError(e));
      return;
    } finally {
      setSiteFixing(false);
    }
    await createFirstSite(lastSiteAttempt.current);
  };

  const stopLeftover = async () => {
    setSiteFixing(true);
    try {
      const res = await envkit.ports.stopConflict();
      if (!res.stopped) {
        toast.error(res.error ? prettifyError(res.error) : t('ux2.onboarding.errPortTitle'));
        return;
      }
    } catch (e) {
      toast.error(prettifyError(e));
      return;
    } finally {
      setSiteFixing(false);
    }
    if (lastSiteAttempt.current) await createFirstSite(lastSiteAttempt.current);
  };

  // The site exists, but its first page doesn't show yet: the last step isn't done.
  const siteUnfinished = createdSite?.check?.state === 'error' || createdSite?.check?.state === 'empty';

  // A folder without a page: serve the subfolder that has one, or write a first page.
  const givePage = async (how: 'folder' | 'page', folder?: string) => {
    if (!createdSite) return;
    setPageFix(how);
    try {
      if (how === 'folder') await envkit.sitesActions.setDocRoot(createdSite.name, folder ?? null);
      else await envkit.sitesActions.addStartPage?.(createdSite.name);
      await recheckSite();
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setPageFix(null);
    }
  };

  const recheckSite = async () => {
    if (!createdSite) return;
    setSiteFixing(true);
    try {
      const check = (await envkit.sitesActions.check?.(createdSite.name)) ?? null;
      // Another site may have been made while this one was asked.
      if (createdSiteName.current !== createdSite.name) return;
      setCreatedSite((prev) => (prev ? { ...prev, check } : prev));
      if (createdSite.trusted && check?.state === 'ok') openCreatedSite();
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setSiteFixing(false);
    }
  };

  const openCreatedSite = () => {
    if (!createdSite) return;
    noteRecentSite(createdSite.name);
    trackSiteOpen(createdSite.framework, createdSite.url);
    void envkit.shell.openExternal(createdSite.url).catch((e) => toast.error(prettifyError(e)));
  };

  // Every import registers sites, and the engine refuses that with no web server: the
  // wizard no longer installs one up front, so an import installs the default first.
  const ensureWebServerForImport = async () => {
    const catalog = (await envkit.services.catalog()) as OnboardCatalogEntry[];
    const current = (await envkit.config()) as { general?: { web_server?: string } } | null;
    const installed = new Set(catalog.filter((c) => c.installed).map((c) => c.id));
    const id = defaultWebServer(ONBOARD_WEB_SERVER_IDS, installed, current?.general?.web_server);
    if (!installed.has(id)) {
      const entry = catalog.find((c) => c.id === id);
      const version = entry?.latestVersion ?? entry?.versions[0]?.version ?? '';
      if (!version) throw new Error(t('ux2.onboarding.noInstallableVersion', { name: webServerLabel(id) }));
      setImportWebServer(id);
      try {
        await envkit.services.install(id, version);
      } finally {
        setImportWebServer(null);
      }
    }
    await envkit.setWebServer(id);
  };

  // Enter the Laragon wizard and auto-detect the install.
  const startLaragon = async () => {
    setStep('laragon');
    setLaraPhase('detect');
    try {
      const info = await envkit.sitesActions.laragonDetect();
      setLaraInfo(info);
      setLaraRoot(info.root);
      setLaraProjects(info.projectsRoots[0] ?? '');
      setLaraPhase('confirm');
    } catch (e) {
      toast.error(prettifyError(e));
      setStep('import');
    }
  };

  const runLaragonImport = async () => {
    setLaraPhase('importing');
    setProgress(t('settings.laragon.starting'));
    const off = envkit.sitesActions.onMigrateProgress((m) => setProgress(m));
    try {
      await ensureWebServerForImport();
      const res = await envkit.sitesActions.migrateLaragon(
        laraProjects.trim(),
        laraRoot.trim() || undefined,
        true, // quiet EnvKit services during import to avoid Laragon conflicts
      );
      setImportResult(res);
      setLaraPhase('result');
    } catch (e) {
      toast.error(prettifyError(e));
      setLaraPhase('confirm');
    } finally {
      off();
      setProgress('');
    }
  };

  const startHerd = async () => {
    setStep('herd');
    setHerdPhase('detect');
    setHerdResult(null);
    try {
      const info = await envkit.sitesActions.herdDetect();
      setHerdInfo(info);
      setHerdPhase('confirm');
    } catch (e) {
      toast.error(prettifyError(e));
      setStep('import');
    }
  };

  const runHerdImport = async () => {
    setHerdPhase('importing');
    setProgress(t('settings.herd.starting'));
    const off = envkit.sitesActions.onMigrateProgress((m) => setProgress(m));
    try {
      await ensureWebServerForImport();
      const res = await envkit.sitesActions.migrateHerd();
      setHerdResult(res);
      setHerdPhase('result');
    } catch (e) {
      toast.error(prettifyError(e));
      setHerdPhase('confirm');
    } finally {
      off();
      setProgress('');
    }
  };

  // Detect XAMPP at a folder (none = search every drive for \xampp).
  const detectXampp = async (root?: string) => {
    const info = await envkit.sitesActions.xamppDetect(root);
    setXamppInfo(info);
    setXamppRoot(info.root);
  };

  const startXampp = async () => {
    setStep('xampp');
    setXamppPhase('detect');
    setXamppResult(null);
    try {
      await detectXampp();
      setXamppPhase('confirm');
    } catch (e) {
      toast.error(prettifyError(e));
      setStep('import');
    }
  };

  const runXamppImport = async () => {
    setXamppPhase('importing');
    setProgress(t('settings.xampp.starting'));
    const off = envkit.sitesActions.onMigrateProgress((m) => setProgress(m));
    try {
      await ensureWebServerForImport();
      const res = await envkit.sitesActions.migrateXampp(xamppRoot.trim() || undefined, xamppDbs);
      setXamppResult(res);
      setXamppPhase('result');
    } catch (e) {
      toast.error(prettifyError(e));
      setXamppPhase('confirm');
    } finally {
      off();
      setProgress('');
    }
  };

  // Detect WampServer at a folder (none = search every drive for \wamp64 / \wamp).
  const detectWamp = async (root?: string) => {
    const info = await envkit.sitesActions.wampDetect(root);
    setWampInfo(info);
    setWampRoot(info.root);
  };

  const startWamp = async () => {
    setStep('wamp');
    setWampPhase('detect');
    setWampResult(null);
    try {
      await detectWamp();
      setWampPhase('confirm');
    } catch (e) {
      toast.error(prettifyError(e));
      setStep('import');
    }
  };

  const runWampImport = async () => {
    setWampPhase('importing');
    setProgress(t('settings.wamp.starting'));
    const off = envkit.sitesActions.onMigrateProgress((m) => setProgress(m));
    try {
      await ensureWebServerForImport();
      const res = await envkit.sitesActions.migrateWamp(wampRoot.trim() || undefined, wampDbs);
      setWampResult(res);
      setWampPhase('result');
    } catch (e) {
      toast.error(prettifyError(e));
      setWampPhase('confirm');
    } finally {
      off();
      setProgress('');
    }
  };

  const HEADINGS: Partial<Record<OnboardStep, { title: string; body?: React.ReactNode }>> = {
    goal: { title: t('ux2.onboarding.goalTitle'), body: t('ux2.onboarding.goalBody') },
    install: project
      ? {
          title: t('ux2.onboarding.projectTitle', {
            name: projectName,
          }),
          body: (
            <Trans
              i18nKey={requiredTools.every((tdef) => toolState[tdef.id] === 'installed') && installedHere.current.size === 0 ? 'ux2.onboarding.projectReadyBody' : 'ux2.onboarding.projectBody'}
              values={{ kind: siteStackLabel(project, t), host: projectHost && siteAuthority(projectHost, config) }}
              components={{ url: <bdi dir="ltr" className="font-mono" /> }}
            />
          ),
        }
      : { title: t('ux2.onboarding.installTitle'), body: t('ux2.onboarding.installBody') },
    import: { title: t('ux2.onboarding.importTitle'), body: t('ux2.onboarding.importBody') },
    site: project ? { title: t('ux2.onboarding.projectTitle', { name: projectName }) } : {
      title: t('ux2.onboarding.siteTitle'),
      body: siteOptions.length > 0 ? t('ux2.onboarding.siteBody') : t('ux2.onboarding.siteNoStarterBody'),
    },
    laragon: { title: t('ux2.onboarding.laragonTitle'), body: t('ux2.onboarding.laragonBody') },
    herd: { title: t('ux2.onboarding.herdTitle'), body: t('ux2.onboarding.herdBody') },
    xampp: { title: t('settings.xampp.title') },
    wamp: { title: t('settings.wamp.title') },
  };
  const heading = HEADINGS[step];

  // Linear position for the step indicator + Back. An import is a branch off the first
  // step; a fresh start has a site step only when the goals can make a site.
  const siteStepAhead = project !== null || goals.size === 0 || showFirstSiteStep(goals, plan.web.included);
  const stepOrder: OnboardStep[] =
    step === 'laragon' || step === 'herd' || step === 'xampp' || step === 'wamp'
      ? ['goal', 'import', step]
      : step === 'import'
        ? ['goal', 'import']
        : ['goal', 'install', ...(step === 'site' || siteStepAhead ? (['site'] as const) : [])];
  const STEP_LABELS: Record<OnboardStep, string> = {
    goal: t('ux2.onboarding.stepGoal'),
    install: t('ux2.onboarding.stepInstall'),
    site: t('ux2.onboarding.stepSite'),
    import: t('ux2.onboarding.stepSource'),
    laragon: t('ux2.onboarding.stepImport'),
    herd: t('ux2.onboarding.stepImport'),
    xampp: t('ux2.onboarding.stepImport'),
    wamp: t('ux2.onboarding.stepImport'),
    success: t('ux2.onboarding.stepDone'),
  };
  const stepIndex = stepOrder.indexOf(step);
  const showChrome = step !== 'success';
  // Back is offered on every step after the first, but not once an import
  // has moved past the editable confirm screen.
  const canGoBack =
    showChrome &&
    stepIndex > 0 &&
    !(step === 'laragon' && laraPhase !== 'confirm') &&
    !(step === 'herd' && herdPhase !== 'confirm') &&
    !(step === 'xampp' && xamppPhase !== 'confirm') &&
    !(step === 'wamp' && wampPhase !== 'confirm') &&
    !(step === 'site' && sitePhase === 'creating');
  // The import roads land on Sites (they bring their own sites).
  const importPath: OnboardingPath =
    step === 'herd' ? 'herd' : step === 'xampp' ? 'xampp' : step === 'wamp' ? 'wamp' : 'laragon';
  // Which side the next page slides in from.
  if (stepIndex !== lastStepIndex.current) {
    stepDir.current = stepIndex >= 0 && stepIndex < lastStepIndex.current ? -1 : 1;
    lastStepIndex.current = stepIndex;
  }

  const goBack = () => {
    if (installingNow) return;
    if (stepIndex > 0) setStep(stepOrder[stepIndex - 1]);
  };

  const migrateSources = (
    [
      { id: 'laragon', title: 'Laragon', body: t('ux.onboarding.laragonBody'), start: startLaragon, windowsOnly: true },
      { id: 'xampp', title: 'XAMPP', body: t('ux.onboarding.xamppBody'), start: startXampp, windowsOnly: true },
      { id: 'wamp', title: 'WampServer', body: t('ux.onboarding.wampBody'), start: startWamp, windowsOnly: true },
      { id: 'herd', title: 'Laravel Herd', body: t('ux.onboarding.herdBody'), start: startHerd, windowsOnly: false },
    ] as const
  ).filter((src) => !src.windowsOnly || envkit.platform === 'win32');
  // What the picked goals would install, shown next to Continue.
  const goalPlan = onboardingPlan(goals, { picked, removed: new Set(), webRemoved });
  const goalTools = goals.size === 0 ? [] : [...(goalPlan.web.included ? [webDef] : []), ...goalPlan.selected.map((id) => ONBOARD_TOOLS[id])].map((tdef) => ({ id: tdef.id, label: toolLabel(tdef) }));
  const readyTools = requiredTools.filter((tdef) => toolState[tdef.id] === 'installed').length;
  // One page from the folder to the live site, so its picture keeps moving instead of restarting.
  const onProjectPage = project !== null && (step === 'install' || (step === 'site' && sitePhase === 'creating'));
  // A project lists only what it still needs; what was here before is in the picture.
  const rowHidden = (id: string) => project !== null && toolState[id] === 'installed' && !installedHere.current.has(id);
  const rows = listTools.filter((tdef) => !rowHidden(tdef.id));
  const rowsNeeded = requiredTools.filter((tdef) => !rowHidden(tdef.id));
  const rowsReady = rowsNeeded.filter((tdef) => toolState[tdef.id] === 'installed').length;
  // Downloads count toward the bar as they run, not only when they finish.
  const installedShare = rowsNeeded.length
    ? rowsNeeded.reduce((sum, tdef) => {
        if (toolState[tdef.id] === 'installed') return sum + 1;
        const running = toolState[tdef.id] === 'installing' && tdef.kind === 'service' ? installProgress[tdef.serviceId]?.percent : 0;
        return sum + (running ?? 0) / 100;
      }, 0) / rowsNeeded.length
    : 0;
  const allReady = requiredTools.length > 0 && readyTools === requiredTools.length;
  const anyFailed = requiredTools.some((tdef) => toolErrors[tdef.id]);
  // Nothing on the list to install, but a goal was chosen: the person still has to tick something.
  const nothingTicked = requiredTools.length === 0;
  const toolsOnlyFinish = !showFirstSiteStep(goals, plan.web.included);
  const pathCommands = pathIdCommands(pathIds);
  const webServerPicker = (
    <Dropdown
      controlSize="sm"
      ariaLabel={t('ux.onboarding.webServer')}
      value={webServer}
      disabled={anyInstalling}
      onChange={(id) => {
        webServerChosen.current = true;
        setWebServer(id);
      }}
      options={ONBOARD_WEB_SERVERS.map((ws) => ({ value: ws.id, label: ws.label, hint: t(ws.blurbKey) }))}
      className="w-32 shrink-0 text-xs"
    />
  );
  const leftUninstalled = toolsLeftUninstalled(
    successPath.current === 'fresh',
    requiredTools.map((tdef) => tdef.id),
    toolState,
  );
  const leftUninstalledNames = requiredTools
    .filter((tdef) => leftUninstalled.includes(tdef.id))
    .map(toolLabel)
    .join(', ');

  return (
    <div
      ref={dialogRef}
      role="dialog"
      aria-modal="true"
      aria-label={t('ux.onboarding.dialogLabel')}
      tabIndex={-1}
      onKeyDown={onDialogKeyDown}
      className="fixed inset-0 z-[var(--z-overlay)] flex flex-col bg-background focus:outline-none"
    >
      <OnboardBackdrop />
      {/* On every page: the success screen needs the logo, the drag area and the window buttons too. */}
        <header
          className={cn(
            'app-drag relative grid h-14 shrink-0 grid-cols-[1fr_auto_1fr] items-center px-4',
            // macOS traffic lights sit on the PHYSICAL left (both directions) —
            // reserve them like TitleBar does, or Back lands under them.
            envkit.platform === 'darwin' && 'pl-[82px]',
            // …and the caption buttons on the physical right (Windows/Linux).
            envkit.platform !== 'darwin' && 'pr-[150px]',
          )}
        >
          <div className="flex justify-start">
            {canGoBack && (
              <button
                type="button"
                onClick={goBack}
                disabled={installingNow}
                className="app-no-drag inline-flex items-center gap-1 rounded-md px-2 py-1.5 text-sm text-text-secondary transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60 disabled:pointer-events-none disabled:opacity-40"
              >
                <Icon name="chevronLeft" size={16} className="rtl:rotate-180" />
                {t('ux.onboarding.back')}
              </button>
            )}
          </div>
          {(stepIndex >= 0 || (step === 'success' && successPath.current === 'fresh')) && (
            <div className="absolute inset-y-0 left-1/2 flex -translate-x-1/2 items-center">
              <OnboardStepper steps={stepOrder.map((k) => STEP_LABELS[k])} current={stepIndex >= 0 ? stepIndex : stepOrder.length - (siteUnfinished ? 1 : 0)} />
            </div>
          )}
          <div className="col-start-3 flex justify-end">
            <span className="inline-flex items-center gap-2 text-xs font-medium text-text-muted">
              <EnvKitLogo className="h-3.5 w-auto" />
              EnvKit
            </span>
          </div>
          {/* The onboarding covers the title bar: the frameless Windows/Linux
              window still needs its caption buttons (physical top-right). */}
          <WindowControls className="absolute right-0 top-0 h-[var(--titlebar-h)]" />
        </header>

      <div className="relative flex min-h-0 flex-1 flex-col items-center overflow-y-auto px-6 py-8 wizard-short:py-3">
        <OnboardPage key={onProjectPage ? 'project' : step === 'site' ? `site-${sitePhase}` : step} dir={stepDir.current} className={cn('my-auto w-full', step === 'goal' ? 'max-w-4xl' : step === 'install' ? (rows.length > 8 ? 'max-w-3xl lg:max-w-5xl' : 'max-w-3xl') : 'max-w-2xl')}>
          {onProjectPage && (
            <Rise className="mb-6 flex justify-center wizard-short:mb-4">
              <ProjectScene
                state={step === 'site' || anyInstalling ? 'working' : 'idle'}
                tools={requiredTools.map((tdef) => tdef.id)}
                host={projectHost}
              />
            </Rise>
          )}
          {showChrome && heading && (
            <OnboardHeading title={heading.title} body={heading.body} headingRef={headingRef} />
          )}

          {importWebServer && (
            <div className="mx-auto mb-5 flex w-full max-w-sm flex-col gap-1.5">
              <span className="text-center text-xs font-medium text-text-secondary">
                {t('ux2.onboarding.installingWebServer', {
                  name: webServerLabel(importWebServer),
                  percent: Math.round(installProgress[importWebServer]?.percent ?? 0),
                })}
              </span>
              <OnboardInstallBar
                percent={installProgress[importWebServer]?.percent}
                message={installProgress[importWebServer]?.message}
              />
            </div>
          )}

        {step === 'goal' && (
          <div
            className="flex w-full flex-col gap-5 wizard-short:gap-3.5 wizard-tight:gap-2.5"
            // A project folder dropped anywhere on this step opens like a chosen one.
            onDragOver={(e) => {
              e.preventDefault();
              if (envkit.sitesActions.inspectProject && !projectBusy) setProjectOver(true);
            }}
            onDragLeave={(e) => {
              if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setProjectOver(false);
            }}
            onDrop={(e) => {
              e.preventDefault();
              setProjectOver(false);
              const file = e.dataTransfer.files?.[0];
              const folder = file && envkit.dialog.pathForFile(file);
              if (folder && envkit.sitesActions.inspectProject && !projectBusy) void chooseProject(folder);
            }}
          >
            {/* What you already have: a project here, or another app's sites. */}
            <Rise
              className={cn(
                'overflow-hidden rounded-2xl border transition-colors duration-200',
                projectOver ? 'border-primary bg-primary/[0.12]' : 'border-border bg-surface',
              )}
            >
              {envkit.sitesActions.inspectProject && (
                <button
                  type="button"
                  disabled={projectBusy}
                  onClick={() => void chooseProject()}
                  className="group flex w-full flex-wrap items-center justify-between gap-x-6 gap-y-5 p-7 text-start transition-colors hover:bg-primary/[0.04] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60 disabled:pointer-events-none wizard-short:px-6 wizard-short:py-4 wizard-tight:py-3.5"
                >
                  <span className="flex min-w-0 flex-1 basis-56 flex-col items-start gap-1">
                    <span className="text-balance text-lg font-semibold leading-6 tracking-tight text-foreground">{t('ux2.onboarding.projectCard')}</span>
                    <span className="text-pretty text-sm leading-5 text-text-secondary">{t('ux2.onboarding.projectCardDesc')}</span>
                    <span className="mt-3.5 flex flex-wrap items-center gap-x-3 gap-y-1.5 wizard-short:mt-2.5 wizard-tight:mt-2">
                      <span className="inline-flex items-center gap-2 rounded-lg bg-primary px-3.5 py-2 text-sm font-semibold leading-5 text-primary-foreground transition-opacity group-hover:opacity-90 wizard-tight:py-1.5">
                        {projectBusy ? <Spinner className="size-4" /> : <Icon name="folder" size={16} />}
                        {t('ux2.onboarding.projectChoose')}
                      </span>
                      <span className="text-sm leading-5 text-text-secondary">{t('ux2.onboarding.projectDrop')}</span>
                    </span>
                  </span>
                  <ProjectScene state={projectBusy ? 'working' : 'idle'} tools={['php', 'nodejs', 'mysql', 'python']} />
                </button>
              )}
              <button
                type="button"
                onClick={() => setStep('import')}
                className={cn(
                  'group flex w-full items-center gap-2.5 px-7 py-3 text-start text-sm leading-5 text-text-secondary transition-colors hover:bg-primary/[0.04] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60 wizard-short:px-6 wizard-short:py-2.5 wizard-tight:py-1.5',
                  envkit.sitesActions.inspectProject && 'border-t border-border',
                )}
              >
                <span className="flex shrink-0 items-center gap-1" aria-hidden>
                  {migrateSources.map((s) => <ToolTile key={s.id} id={s.id} size={22} />)}
                </span>
                <span className="min-w-0 flex-1">
                  {t('ux2.onboarding.movingFrom', { apps: new Intl.ListFormat(i18n.language, { type: 'disjunction' }).format(migrateSources.map((s) => s.title)) })}
                </span>
                <Icon name="chevronRight" size={16} className="shrink-0 text-text-muted transition-transform duration-200 group-hover:translate-x-0.5 rtl:rotate-180 rtl:group-hover:-translate-x-0.5" />
              </button>
            </Rise>
            <Rise className="-mb-2 mt-1 flex flex-wrap items-baseline justify-between gap-x-4 wizard-tight:-mb-1 wizard-tight:mt-0">
              <p className="text-sm font-medium leading-5 text-foreground">{t('ux2.onboarding.orNew')}</p>
              <p className="text-xs leading-5 text-text-secondary">{t('ux2.onboarding.orNewHint')}</p>
            </Rise>
            <div ref={goalGrid} className="grid grid-cols-2 gap-3 md:grid-cols-4 wizard-tight:gap-2">
              {(allGoals ? ONBOARD_GOALS : ONBOARD_GOALS.slice(0, FIRST_GOALS)).map((goal) => (
                <ChoiceCard
                  key={goal.id}
                  mode="check"
                  layout="row"
                  selected={goals.has(goal.id)}
                  onClick={() => toggleGoal(goal.id)}
                  logo={
                    <NodeTile hue={goal.hue} size={40} glow={false}>
                      {goal.logo}
                    </NodeTile>
                  }
                  title={goal.titleKey ? t(goal.titleKey) : goal.title}
                  description={t(goal.descKey)}
                />
              ))}
            </div>
            {!allGoals && (
              <Rise className="-mt-1 flex">
                <WholeWidth>
                  <Button
                    variant="ghost"
                    size="sm"
                    aria-expanded={false}
                    onClick={() => {
                      setAllGoals(true);
                      // The button is gone now: a keyboard user goes on from the first new card.
                      requestAnimationFrame(() => goalGrid.current?.querySelectorAll('button')[FIRST_GOALS]?.focus({ preventScroll: true }));
                    }}
                  >
                    {t('ux2.onboarding.moreGoals')}
                    <Icon name="chevronDown" size={14} />
                  </Button>
                </WholeWidth>
              </Rise>
            )}
            {/* Continue is there from the start, off: it says that a card is a choice, not an install. */}
            <Rise className={cn(ONBOARD_ACTIONS, 'min-h-16 wizard-tight:min-h-12 wizard-tight:py-1.5')}>
              <Button variant="link" onClick={() => skipOnboarding('goal')}>
                {t('ux2.onboarding.skipForNow')}
              </Button>
              <span className="flex items-center gap-3">
                <ToolStack tools={goalTools} />
                <WholeWidth>
                  <Button variant="primary" disabled={goals.size === 0} onClick={continueFromGoals}>
                    {t('ux2.onboarding.continue')}
                    <Icon name="chevronRight" size={16} className="rtl:rotate-180" />
                  </Button>
                </WholeWidth>
              </span>
            </Rise>
          </div>
        )}

        {step === 'import' && (
          <div className="mx-auto flex w-full max-w-xl flex-col gap-5">
            <div>
              <OnboardGroupLabel>{t('ux.onboarding.moveFrom')}</OnboardGroupLabel>
              {/* The Laragon, XAMPP and WampServer importers are Windows-only, so
                  a Mac shows just Herd (as a full-width row, not a lone grid
                  tile); Windows' four sources sit in a 2×2 grid. */}
              <div
                className={cn(
                  'grid gap-3',
                  migrateSources.length > 1 &&
                    (migrateSources.length % 2 === 0 ? 'sm:grid-cols-2' : 'sm:grid-cols-3'),
                )}
              >
                {migrateSources.map((src) => (
                  <ChoiceCard
                    key={src.id}
                    mode="action"
                    layout={migrateSources.length > 1 ? 'stack' : 'row'}
                    disabled={installingNow}
                    onClick={() => void src.start()}
                    logo={<ToolTile id={src.id} size={40} />}
                    title={src.title}
                    description={src.body}
                  />
                ))}
              </div>
            </div>
            <ChoiceCard
              mode="action"
              layout="row"
              disabled={installingNow}
              onClick={() => {
                void (async () => {
                  setBackupBusy(true);
                  const off = envkit.portable.onImportProgress(setBackupProgress);
                  try {
                    const res = await envkit.portable.import();
                    if (res.canceled) return;
                    if (res.ok) {
                      // A backup restores its own services, but one without a web
                      // server would leave its sites unservable.
                      await ensureWebServerForImport().catch((e) => toast.error(prettifyError(e)));
                      setBackupResult(res.result ?? null);
                      successPath.current = 'backup';
                      setStep('success');
                    } else {
                      toast.error(res.error ? prettifyError(res.error) : t('settings.portable.importFailed'));
                    }
                  } catch (e) {
                    toast.error(prettifyError(e));
                  } finally {
                    off();
                    setBackupBusy(false);
                    setBackupProgress('');
                  }
                })();
              }}
              logo={<ToolTile id="portable" size={44} />}
              title={t('ux.onboarding.importBackup')}
              description={t('ux.onboarding.importBackupBody')}
            />
            {backupProgress && (
              <p className="truncate text-center text-xs text-text-secondary" aria-live="polite" dir="ltr">
                {backupProgress}
              </p>
            )}
          </div>
        )}

        {step === 'laragon' && (
          <div className="mx-auto w-full max-w-sm">
            {laraPhase === 'detect' && (
              <p className="text-center text-sm text-text-secondary">{t('ux2.onboarding.detectingLaragon')}</p>
            )}

            {laraPhase === 'confirm' && (
              <div className="flex flex-col gap-4">
                {laraInfo && !laraInfo.found && (
                  <Callout tone="warning" className="text-xs">
                    {t('ux2.onboarding.laragonNotFound', { root: laraInfo.root })}
                  </Callout>
                )}
                <label className="flex flex-col gap-1 text-xs text-text-secondary">
                  {t('settings.laragon.rootLabel')}
                  <Input dir="ltr" value={laraRoot} onChange={(e) => setLaraRoot(e.target.value)} />
                </label>
                <label className="flex flex-col gap-1 text-xs text-text-secondary">
                  {t('settings.laragon.projectsLabel')}
                  <Input
                    dir="ltr"
                    value={laraProjects}
                    onChange={(e) => setLaraProjects(e.target.value)}
                    placeholder="D:\www"
                  />
                </label>
                {laraInfo && (
                  <div className="rounded-lg border border-border bg-background/40 p-3 text-xs text-text-secondary">
                    <div className="mb-1 font-semibold text-text-secondary">{t('settings.laragon.detected')}</div>
                    <div>{t('ux2.onboarding.phpLine', { value: laraInfo.php.join(', ') || '—' })}</div>
                    <div>
                      {t('ux2.onboarding.databaseLine', {
                        value: laraInfo.db.version
                          ? `${laraInfo.db.family} ${laraInfo.db.version} · ${t('ux2.onboarding.dbCount', { n: laraInfo.db.databases.length })}`
                          : '—',
                      })}
                    </div>
                    <div>{t('ux2.onboarding.nodeLine', { value: laraInfo.node ?? '—' })}</div>
                  </div>
                )}
                {laraInfo && laraInfo.db.databases.length > 0 && (
                  <label className="flex cursor-pointer items-center gap-2 text-xs text-foreground">
                    <Checkbox
                      checked={importDbs}
                      onChange={(e) => setImportDbs(e.target.checked)}
                    />
                    {t('settings.xampp.importDatabases', { count: laraInfo.db.databases.length })}
                    {laraInfo.db.family === 'mysql' ? ` ${t('ux2.onboarding.mysqlToMariadb')}` : ''}
                  </label>
                )}
                <div className="flex items-center justify-between gap-3">
                  <Button variant="link" size="sm"
                    onClick={() => setStep('import')}
                  >
                    {t('ux.onboarding.back')}
                  </Button>
                  <Button
                    variant="primary"
                    disabled={!laraProjects.trim()}
                    onClick={() => void runLaragonImport()}
                  >
                    {t('settings.xampp.import')}
                  </Button>
                </div>
              </div>
            )}

            {laraPhase === 'importing' && (
              <div className="flex flex-col items-center gap-4 py-4 text-center">
                <Spinner className="size-8 text-primary" />
                <p className="text-sm text-text-secondary" aria-live="polite">
                  {progress || t('settings.laragon.starting')}
                </p>
                <p className="text-2xs text-text-secondary">{t('ux2.onboarding.takesMinutes')}</p>
              </div>
            )}

            {laraPhase === 'result' && importResult && (
              <OnboardSuccess
                title={t('ux.onboarding.importedFrom', { tool: 'Laragon' })}
                nothingNew={importNothingNew(importResult)}
                onDone={() => done(onboardingDoneRoute(importPath, null))}
              >
                <ImportSummary
                  rows={[
                    [t('settings.laragon.addedLabel'), importResult.added.length],
                    [t('settings.laragon.skippedLabel'), importResult.skipped.length],
                    [t('settings.laragon.dbLabel'), importResult.databases.length],
                    [t('settings.laragon.versionsLabel'), importResult.installedVersions],
                    [t('settings.laragon.extLabel'), importResult.phpExtensions.length],
                  ]}
                  notes={importResult.dbNote ? [[t('settings.laragon.dbNote'), importResult.dbNote] as [string, string]] : []}
                />
              </OnboardSuccess>
            )}
          </div>
        )}

        {step === 'herd' && (
          <div className="mx-auto w-full max-w-sm">
            {herdPhase === 'detect' && (
              <p className="text-center text-sm text-text-secondary">{t('ux2.onboarding.detectingHerd')}</p>
            )}

            {herdPhase === 'confirm' && (
              <div className="flex flex-col gap-4">
                {!herdInfo && (
                  <Callout tone="warning" className="text-xs">
                    {t('ux2.onboarding.herdNotFound')}
                  </Callout>
                )}
                {herdInfo && (
                  <div className="rounded-lg border border-border bg-background/40 p-3 text-xs text-text-secondary">
                    <div className="mb-1 font-semibold text-text-secondary">{t('settings.herd.detected')}</div>
                    <div>
                      {t('ux2.onboarding.sitesLine', {
                        value: `${herdInfo.sites.length}${
                          herdInfo.sites.length
                            ? ` (${herdInfo.sites
                                .slice(0, 5)
                                .map((s) => s.name)
                                .join(', ')}${herdInfo.sites.length > 5 ? ', …' : ''})`
                            : ''
                        }`,
                      })}
                    </div>
                    <div>{t('ux2.onboarding.phpBuildsLine', { value: herdInfo.phpVersions.join(', ') || '—' })}</div>
                    <div>{t('ux2.onboarding.tldLine', { value: herdInfo.tld })}</div>
                    <div className="mt-2 text-text-muted">{t('ux2.onboarding.herdProNote')}</div>
                  </div>
                )}
                <div className="flex items-center justify-between gap-3">
                  <Button variant="link" size="sm"
                    onClick={() => setStep('import')}
                  >
                    {t('ux.onboarding.back')}
                  </Button>
                  <Button
                    variant="primary"
                    disabled={!herdInfo || herdInfo.sites.length === 0}
                    onClick={() => void runHerdImport()}
                  >
                    {t('settings.xampp.import')}
                  </Button>
                </div>
              </div>
            )}

            {herdPhase === 'importing' && (
              <div className="flex flex-col items-center gap-4 py-4 text-center">
                <Spinner className="size-8 text-primary" />
                <p className="text-sm text-text-secondary" aria-live="polite">
                  {progress || t('settings.herd.starting')}
                </p>
              </div>
            )}

            {herdPhase === 'result' && herdResult && (
              <OnboardSuccess
                title={t('ux.onboarding.importedFrom', { tool: 'Laravel Herd' })}
                nothingNew={herdResult.imported.length === 0}
                onDone={() => done(onboardingDoneRoute(importPath, null))}
              >
                <ImportSummary
                  rows={[
                    [t('settings.herd.addedLabel'), herdResult.imported.length],
                    [t('settings.herd.skippedLabel'), herdResult.skipped.length],
                    [t('settings.herd.missingPhpLabel'), herdResult.missingPhp],
                  ]}
                  notes={herdResult.notes.map((n) => ['', n] as [string, string])}
                />
              </OnboardSuccess>
            )}
          </div>
        )}

        {step === 'xampp' && (
          <div className="mx-auto w-full max-w-sm">
            {xamppPhase === 'detect' && (
              <p className="text-center text-sm text-text-secondary">{t('settings.xampp.detecting')}</p>
            )}

            {xamppPhase === 'confirm' && (
              <div className="flex flex-col gap-4">
                {xamppInfo && !xamppInfo.found && (
                  <Callout tone="warning" className="text-xs">
                    {t('settings.xampp.noneFound')}
                  </Callout>
                )}
                <label className="flex flex-col gap-1 text-xs text-text-secondary">
                  {t('settings.xampp.rootLabel')}
                  <Input
                    dir="ltr"
                    value={xamppRoot}
                    onChange={(e) => setXamppRoot(e.target.value)}
                    onBlur={() => void detectXampp(xamppRoot.trim() || undefined).catch(() => {})}
                    placeholder="C:\xampp"
                  />
                </label>
                {xamppInfo?.found && (
                  <div className="rounded-lg border border-border bg-background/40 p-3 text-xs text-text-secondary">
                    <div className="mb-1 font-semibold text-text-secondary">
                      {t('settings.xampp.detected')}
                    </div>
                    <div>
                      {t('dashboard.siteCount', { count: xamppInfo.sites.length })}
                      {xamppInfo.sites.length
                        ? ` (${xamppInfo.sites.slice(0, 5).map((s) => s.hostname ?? s.name).join(', ')}${
                            xamppInfo.sites.length > 5 ? ', …' : ''
                          })`
                        : ''}
                    </div>
                    <div>PHP {xamppInfo.php.version ?? '—'}</div>
                    <div>
                      {xamppInfo.db.version
                        ? `${xamppInfo.db.family} ${xamppInfo.db.version} · ${t('settings.xampp.databaseCount', { count: xamppInfo.db.databases.length })}`
                        : '—'}
                    </div>
                  </div>
                )}
                {xamppInfo?.found && xamppInfo.db.databases.length > 0 && (
                  <label className="flex cursor-pointer items-center gap-2 text-xs text-foreground">
                    <Checkbox
                      checked={xamppDbs}
                      onChange={(e) => setXamppDbs(e.target.checked)}
                    />
                    {t('settings.xampp.importDatabases', { count: xamppInfo.db.databases.length })}
                  </label>
                )}
                <div className="flex items-center justify-between gap-3">
                  <Button variant="link" size="sm"
                    onClick={() => setStep('import')}
                  >
                    {t('settings.xampp.back')}
                  </Button>
                  <Button
                    variant="primary"
                    disabled={!xamppInfo?.found}
                    onClick={() => void runXamppImport()}
                  >
                    {t('settings.xampp.import')}
                  </Button>
                </div>
              </div>
            )}

            {xamppPhase === 'importing' && (
              <div className="flex flex-col items-center gap-4 py-4 text-center">
                <Spinner className="size-8 text-primary" />
                <p className="text-sm text-text-secondary" aria-live="polite">
                  {progress || t('settings.xampp.starting')}
                </p>
                <p className="text-2xs text-text-secondary">{t('settings.xampp.dontClose')}</p>
              </div>
            )}

            {xamppPhase === 'result' && xamppResult && (
              <OnboardSuccess
                title={t('settings.xampp.successTitle')}
                nothingNew={importNothingNew(xamppResult)}
                onDone={() => done(onboardingDoneRoute(importPath, null))}
              >
                <ImportSummary
                  rows={[
                    [t('settings.xampp.addedLabel'), xamppResult.added.length],
                    [t('settings.xampp.skippedLabel'), xamppResult.skipped.length],
                    [t('settings.xampp.dbLabel'), xamppResult.databases.length],
                    [t('settings.xampp.versionsLabel'), xamppResult.installedVersions],
                    [t('settings.xampp.extLabel'), xamppResult.phpExtensions.length],
                  ]}
                  notes={xamppResult.dbNote ? [[t('settings.xampp.dbNote'), xamppResult.dbNote] as [string, string]] : []}
                />
              </OnboardSuccess>
            )}
          </div>
        )}

        {step === 'wamp' && (
          <div className="mx-auto w-full max-w-sm">
            {wampPhase === 'detect' && (
              <p className="text-center text-sm text-text-secondary">{t('settings.wamp.detecting')}</p>
            )}

            {wampPhase === 'confirm' && (
              <div className="flex flex-col gap-4">
                {wampInfo && !wampInfo.found && (
                  <Callout tone="warning" className="text-xs">
                    {t('settings.wamp.noneFound')}
                  </Callout>
                )}
                <label className="flex flex-col gap-1 text-xs text-text-secondary">
                  {t('settings.wamp.rootLabel')}
                  <Input
                    dir="ltr"
                    value={wampRoot}
                    onChange={(e) => setWampRoot(e.target.value)}
                    onBlur={() => void detectWamp(wampRoot.trim() || undefined).catch(() => {})}
                    placeholder="C:\wamp64"
                  />
                </label>
                {wampInfo?.found && (
                  <div className="rounded-lg border border-border bg-background/40 p-3 text-xs text-text-secondary">
                    <div className="mb-1 font-semibold text-text-secondary">{t('settings.xampp.detected')}</div>
                    <div>
                      {t('dashboard.siteCount', { count: wampInfo.sites.length })}
                      {wampInfo.sites.length
                        ? ` (${wampInfo.sites
                            .slice(0, 5)
                            .map((s) => s.hostname ?? `${s.name}.test`)
                            .join(', ')}${wampInfo.sites.length > 5 ? ', …' : ''})`
                        : ''}
                    </div>
                    <div>PHP {wampInfo.php.version ?? '—'}</div>
                    {wampInfo.dbs.map((d) => (
                      <div key={d.engine}>
                        {d.engine === 'mariadb' ? 'MariaDB' : 'MySQL'} {d.version ?? ''} ·{' '}
                        {t('settings.wamp.port', { port: d.port })} ·{' '}
                        {t('settings.xampp.databaseCount', { count: d.databases.length })}
                        {d.isDefault && wampInfo.dbs.length > 1 ? ` (${t('settings.wamp.defaultEngine')})` : ''}
                      </div>
                    ))}
                    {wampInfo.dbs.length > 1 && <div className="mt-1">{t('settings.wamp.oneServer')}</div>}
                  </div>
                )}
                {wampInfo?.found && (
                  <WampHeldNotice
                    info={wampInfo}
                    importDatabases={wampDbs && wampInfo.dbs.some((d) => d.databases.length > 0)}
                  />
                )}
                {wampInfo?.found && wampInfo.dbs.some((d) => d.databases.length > 0) && (
                  <label className="flex cursor-pointer items-center gap-2 text-xs text-foreground">
                    <Checkbox
                      checked={wampDbs}
                      onChange={(e) => setWampDbs(e.target.checked)}
                    />
                    {t('settings.xampp.importDatabases', {
                      count: wampInfo.dbs.reduce((n, d) => n + d.databases.length, 0),
                    })}
                  </label>
                )}
                <div className="flex items-center justify-between gap-3">
                  <Button variant="link" size="sm"
                    onClick={() => setStep('import')}
                  >
                    {t('settings.xampp.back')}
                  </Button>
                  <Button variant="primary" disabled={!wampInfo?.found} onClick={() => void runWampImport()}>
                    {t('settings.xampp.import')}
                  </Button>
                </div>
              </div>
            )}

            {wampPhase === 'importing' && (
              <div className="flex flex-col items-center gap-4 py-4 text-center">
                <Spinner className="size-8 text-primary" />
                <p className="text-sm text-text-secondary" aria-live="polite">
                  {progress || t('settings.wamp.starting')}
                </p>
                <p className="text-2xs text-text-secondary">{t('settings.xampp.dontClose')}</p>
              </div>
            )}

            {wampPhase === 'result' && wampResult && (
              <OnboardSuccess
                title={t('settings.wamp.successTitle')}
                nothingNew={importNothingNew(wampResult)}
                onDone={() => done(onboardingDoneRoute(importPath, null))}
              >
                <ImportSummary
                  rows={[
                    [t('settings.xampp.addedLabel'), wampResult.added.length],
                    [t('settings.xampp.skippedLabel'), wampResult.skipped.length],
                    [t('settings.xampp.dbLabel'), wampResult.databases.length],
                    [t('settings.xampp.versionsLabel'), wampResult.installedVersions],
                    [t('settings.xampp.extLabel'), wampResult.phpExtensions.length],
                  ]}
                  notes={[
                    ...(wampResult.dbNote ? [[t('settings.xampp.dbNote'), wampResult.dbNote] as [string, string]] : []),
                    ...(wampResult.note ? [['', wampResult.note] as [string, string]] : []),
                  ]}
                />
              </OnboardSuccess>
            )}
          </div>
        )}

        {step === 'success' && createdSite?.check?.state === 'error' && (
          <SiteProblem
            site={createdSite}
            check={createdSite.check}
            busy={siteFixing}
            onRetry={() => void recheckSite()}
            onLogs={() => done(`/sites/${encodeURIComponent(createdSite.name)}?tab=logs`)}
            onEditor={() => void envkit.site.openInEditor(createdSite.name).catch((e) => toast.error(prettifyError(e)))}
            onOpen={openCreatedSite}
            onDone={() => done(onboardingDoneRoute(successPath.current, createdSite.name))}
          />
        )}

        {step === 'success' && createdSite?.check?.state === 'empty' && (
          <SiteNoPage
            site={createdSite}
            check={createdSite.check}
            busy={pageFix}
            onUseFolder={(folder) => void givePage('folder', folder)}
            onAddPage={() => void givePage('page')}
            onOpen={openCreatedSite}
            onDone={() => done(onboardingDoneRoute(successPath.current, createdSite.name))}
          />
        )}

        {step === 'success' && createdSite && !siteUnfinished && (
          <OnboardSuccess
            title={t('ux2.onboarding.siteLiveTitle')}
            openSecond={!createdSite.trusted}
            scene={<SiteLiveScene tools={requiredTools.map((tdef) => tdef.id)} url={createdSite.url} onOpen={openCreatedSite} />}
            onDone={() => done(onboardingDoneRoute(successPath.current, createdSite.name))}
            onOpen={openCreatedSite}
            onTour={() => {
              done(onboardingDoneRoute(successPath.current, createdSite.name));
              window.dispatchEvent(new Event(REPLAY_TOUR_EVENT));
            }}
          >
            {createdSite.trusted ? (
              <p className="text-sm text-text-secondary">{t('ux2.onboarding.siteLiveBody')}</p>
            ) : (
              <Callout
                tone="warning"
                className="mx-auto max-w-md text-start text-xs"
                actions={
                  <Button size="sm" variant="primary" busy={siteFixing} onClick={() => void trustCert()}>
                    {t('ux2.onboarding.trustCert')}
                  </Button>
                }
              >
                {t('ux2.onboarding.siteLiveUntrusted')}
              </Callout>
            )}
          </OnboardSuccess>
        )}

        {step === 'success' && !createdSite && (
          <OnboardSuccess
            title={
              leftUninstalled.length > 0 || backupRestoreIncomplete(backupResult)
                ? t('ux2.onboarding.incompleteTitle')
                : t('ux.onboarding.allSet')
            }
            incomplete={leftUninstalled.length > 0 || backupRestoreIncomplete(backupResult)}
            onDone={() =>
              done(onboardingDoneRoute(successPath.current, null, !toolsOnlyFinish && leftUninstalled.length === 0))
            }
          >
            <p className={cn('text-sm text-text-secondary', backupRestoreIncomplete(backupResult) && 'hidden')}>
              {leftUninstalled.length > 0 ? (
                <bdi>{t('ux2.onboarding.incompleteBody', { names: leftUninstalledNames })}</bdi>
              ) : (
                t(toolsOnlyFinish && successPath.current === 'fresh' ? 'ux2.onboarding.toolsReadyBody' : 'ux.onboarding.allSetBody')
              )}
            </p>
            {backupResult && (
              <div className="mt-3 flex flex-col gap-1 rounded-lg border border-border bg-background/40 p-3 text-start text-xs text-text-secondary">
                <span>
                  {t('settings.portable.resultServices', { count: backupResult.installedServices.length })} ·{' '}
                  {t('settings.portable.resultSites', { count: backupResult.addedSites.length })}
                </span>
                {backupResult.skippedSites.length > 0 && (
                  <span className="text-warning">
                    {t('settings.portable.skippedSites', { sites: backupResult.skippedSites.join(', ') })}
                  </span>
                )}
                {(backupResult.switchedOff?.length ?? 0) > 0 && (
                  <bdi>{t('settings.portable.switchedOff', { names: backupResult.switchedOff?.join(', ') })}</bdi>
                )}
                {(backupResult.devServerReset?.length ?? 0) > 0 && (
                  <bdi>{t('settings.portable.devServerReset', { names: backupResult.devServerReset?.join(', ') })}</bdi>
                )}
                {backupResult.errors.slice(0, 8).map((err) => {
                  // "install nginx 1.28.0: <raw error>": keep what failed, say why in plain words.
                  const at = err.indexOf(': ');
                  return (
                    <bdi key={err} className="text-danger">
                      {at > 0 ? `${err.slice(0, at)}: ${prettifyError(err.slice(at + 2))}` : prettifyError(err)}
                    </bdi>
                  );
                })}
              </div>
            )}
            <OnboardPathHint commands={pathCommands} />
          </OnboardSuccess>
        )}

        {step === 'site' && sitePhase === 'choose' && (
          <div className="mx-auto flex w-full max-w-xl flex-col gap-5">
            {siteOptions.length > 0 && (
              <div className="flex flex-col gap-2.5">
                <div className="grid gap-3" role="radiogroup" aria-label={t('ux2.onboarding.siteTitle')}>
                  {siteOptions.map((opt) => {
                    const meta = FIRST_SITE_STARTERS[opt.id];
                    return (
                      <ChoiceCard
                        key={opt.id}
                        mode="radio"
                        layout="row"
                        selected={siteStarter === opt.id}
                        onClick={() => setSiteChoice(opt.id)}
                        logo={
                          <NodeTile hue={meta.hue} size={44}>
                            <FrameworkLogo id={meta.logo} size={24} />
                          </NodeTile>
                        }
                        title={t(meta.titleKey)}
                        badge={
                          opt.recommended ? (
                            <Badge tone="accent">{t('ux.onboarding.recommended')}</Badge>
                          ) : opt.slow ? (
                            <Badge tone="neutral">{t('ux2.onboarding.starterSlow')}</Badge>
                          ) : undefined
                        }
                        description={t(meta.descKey)}
                      />
                    );
                  })}
                </div>
                <p className="text-xs text-text-secondary">
                  {t('ux2.onboarding.siteWillBeAt')}{' '}
                  <span dir="ltr" className="font-mono text-foreground">
                    {httpsUrl(sitePreviewHost, configHttpsPort(config))}
                  </span>
                </p>
              </div>
            )}
            <ChoiceCard
              mode="action"
              layout="row"
              onClick={() => void linkFirstSiteFolder()}
              logo={
                <NodeTile hue="#2dd4aa" size={44}>
                  <Icon name="folder" size={22} />
                </NodeTile>
              }
              title={t('ux2.onboarding.linkFolderTitle')}
              description={t('ux2.onboarding.linkFolderDesc')}
            />
            <div className="flex items-center justify-between gap-3">
              <Button variant="link"
                onClick={() => setStep('success')}
              >
                {t('ux2.onboarding.skipForNow')}
              </Button>
              {siteStarter && (
                <Button
                  variant="primary"
                  onClick={() => void createFirstSite({ kind: 'starter', starter: siteStarter })}
                >
                  {t('ux2.onboarding.createSite', { host: sitePreviewHost })}
                  <Icon name="chevronRight" size={16} className="rtl:rotate-180" />
                </Button>
              )}
            </div>
          </div>
        )}

        {step === 'site' && sitePhase === 'creating' && (
          <div className={cn('mx-auto flex w-full max-w-sm flex-col items-center gap-4 text-center', onProjectPage ? 'min-h-[152px]' : 'py-4')}>
            {!onProjectPage && (
              <div className="mb-3">
                <ProjectScene
                  state="working"
                  tools={requiredTools.map((tdef) => tdef.id)}
                  host={siteCreatingName ? siteHostnameFor(siteCreatingName, siteTld) : '\u00a0'}
                />
              </div>
            )}
            <p className="text-sm font-medium text-foreground">
              {siteCreatingName
                ? t('ux2.onboarding.creatingSite', { host: siteHostnameFor(siteCreatingName, siteTld) })
                : t('ux2.onboarding.creatingSiteUnnamed')}
            </p>
            <p className="min-h-4 max-w-full truncate text-xs text-text-secondary" aria-live="polite">
              {siteProgress ||
                (lastSiteAttempt.current?.kind === 'starter' &&
                (lastSiteAttempt.current.starter === 'laravel' || lastSiteAttempt.current.starter === 'vite')
                  ? t('ux2.onboarding.creatingSlowHint')
                  : t('ux2.onboarding.creatingFastHint'))}
            </p>
            {siteCancellable && (
              <Button size="sm" variant="ghost" busy={siteCancelling} onClick={cancelFirstSite}>
                {t('ux2.onboarding.cancelCreate')}
              </Button>
            )}
          </div>
        )}

        {step === 'site' && sitePhase === 'error' && siteError && (
          <div className="mx-auto flex w-full max-w-md flex-col gap-4">
            <Callout role="alert" tone="danger" title={heldPort && heldApp ? t('ux2.onboarding.portTitle', { app: heldApp, port: heldPort.port }) : t(siteError.project ? 'ux2.onboarding.errProjectTitle' : FIRST_SITE_ERRORS[siteError.kind].titleKey)}>
              {heldPort && (portHolder || heldApp) ? (
                <>
                  <p>
                    {t('ux2.onboarding.portBody')}{' '}
                    {portHolder && !portHolder.closable &&
                      (portHolder.keep === 'system' || !portHolder.keep || portHolder.keep === 'envkit'
                        ? t(heldPort.system ? 'serviceDetail.portHeld.system' : 'serviceDetail.portHeld.unknown', { port: heldPort.port })
                        : t(`serviceDetail.portHeld.keep.${portHolder.keep}`))}
                  </p>
                  {portHolder?.other?.https && siteCreatingName && (
                    <p className="mt-1.5">
                      <Trans
                        i18nKey="ux2.onboarding.portUrl"
                        values={{ url: httpsUrl(siteHostnameFor(siteCreatingName, siteTld), portHolder.other.https) }}
                        components={{ u: <bdi dir="ltr" className="inline-block whitespace-nowrap font-mono text-foreground" /> }}
                      />
                    </p>
                  )}
                </>
              ) : (
                <p>{t(siteError.project ? 'ux2.onboarding.errProjectNext' : FIRST_SITE_ERRORS[siteError.kind].nextKey)}</p>
              )}
              {siteError.detail && !(heldPort && heldApp) && (
                <p className="mt-1.5 break-words text-xs text-text-muted">{siteError.detail}</p>
              )}
              {ownLeftover && (
                <div className="mt-2">
                  <Button size="sm" variant="outline" busy={siteFixing} onClick={() => void stopLeftover()}>
                    {t('ux2.onboarding.stopConflict')}
                  </Button>
                </div>
              )}
              {siteError.kind === 'cert' && (
                <div className="mt-2">
                  <Button
                    size="sm"
                    variant="outline"
                    busy={siteFixing}
                    onClick={() => void trustCert()}
                  >
                    {t('ux2.onboarding.trustCert')}
                  </Button>
                </div>
              )}
            </Callout>
            <div className="flex flex-wrap items-center justify-between gap-3">
              <Button variant="link"
                onClick={() => setStep('success')}
              >
                {t('ux2.onboarding.skipForNow')}
              </Button>
              <div className="flex flex-wrap items-center gap-2">
                {/* Another starter wouldn't free the port. */}
                {!heldPort && (
                  <Button variant="ghost" disabled={siteFixing} onClick={() => (project ? setStep('goal') : setSitePhase('choose'))}>
                    {t(project ? 'ux2.onboarding.projectOther' : 'ux2.onboarding.pickAnother')}
                  </Button>
                )}
                {portHolder?.other && (
                  <Button variant="primary" disabled={siteFixing} onClick={() => void freePort('move')}>
                    {t('serviceDetail.portHeld.use', { port: portHolder.other.port })}
                  </Button>
                )}
                {portHolder?.closable && portHolder.app && (
                  <Button variant={portHolder.other ? 'outline' : 'primary'} busy={siteFixing} onClick={() => void freePort('close')}>
                    {t('serviceDetail.portHeld.closeRetry', { app: portHolder.app })}
                  </Button>
                )}
                {!portHolder?.closable && <Button
                  variant={portHolder?.other ? 'outline' : 'primary'}
                  disabled={siteFixing || !lastSiteAttempt.current}
                  onClick={() => lastSiteAttempt.current && void createFirstSite(lastSiteAttempt.current)}
                >
                  <Icon name="refresh" size={15} />
                  {t('ux2.onboarding.retry')}
                </Button>}
              </div>
            </div>
          </div>
        )}

        {step === 'install' && (
          <div className={cn('mx-auto flex w-full flex-col gap-4 wizard-short:gap-3', rows.length < 4 && 'max-w-md')}>
            {(nothingTicked || rowsNeeded.length > 1) && (
            <Rise className="flex items-center justify-between gap-3">
              <span className="text-xs font-medium leading-5 tabular-nums text-text-secondary">
                {nothingTicked ? (
                  t('ux2.onboarding.pickHint')
                ) : (
                  <RollingCount value={rowsReady}>
                    {t('ux2.onboarding.readyCount', { ready: rowsReady, total: rowsNeeded.length })}
                  </RollingCount>
                )}
              </span>
              <span className="h-1.5 w-36 overflow-hidden rounded-full bg-foreground/10" aria-hidden>
                <motion.span
                  className="block h-full w-full origin-left rounded-full bg-primary rtl:origin-right"
                  initial={false}
                  animate={{ scaleX: installedShare }}
                  transition={REFLOW}
                />
              </span>
            </Rise>
            )}
            {rows.length > 0 && (
              <ul className={cn('grid gap-3 wizard-short:gap-2', rows.length > 3 && 'md:grid-cols-2', rows.length > 8 && 'lg:grid-cols-3')}>
                {rows.map((tdef) => {
                  const st = toolState[tdef.id] ?? 'unknown';
                  const svcProgress = tdef.kind === 'service' ? installProgress[tdef.serviceId] : undefined;
                  const isWebRow = tdef.id === webServer;
                  const toolId = tdef.id as OnboardToolId;
                  const needHere = isWebRow ? undefined : project?.needs.find((n) => n.id === toolId);
                  const isPickable = !isWebRow && (plan.pickable.includes(toolId) || plan.removable.includes(toolId));
                  const onList = isWebRow || plan.selected.includes(toolId);
                  const tickable = isPickable && (st === 'missing' || st === 'unknown');
                  return (
                    <motion.li
                      key={tdef.id}
                      layout="position"
                      variants={RISE}
                      transition={{ layout: REFLOW }}
                      className={cn(
                        'relative flex min-w-0 flex-col justify-center gap-2 overflow-hidden rounded-2xl border px-3.5 py-3 transition-colors duration-300 wizard-short:py-2.5',
                        // An odd last card fills its row instead of leaving a hole.
                        rows.length > 3 && rows.length % 2 === 1 && 'md:last:col-span-2',
                        rows.length > 8 && 'lg:last:col-span-1',
                        st === 'installing' ? 'border-primary/50 bg-primary/[0.06]' : onList ? 'border-border bg-surface/50' : 'border-border/60',
                      )}
                    >
                      <div className={cn('flex items-center gap-3 transition-opacity duration-200', !onList && 'opacity-60')}>
                        {tickable && (
                          <Checkbox
                            aria-label={toolLabel(tdef)}
                            checked={onList}
                            disabled={anyInstalling}
                            onChange={() => togglePicked(toolId)}
                          />
                        )}
                        <NodeTile id={tdef.kind === 'service' ? tdef.serviceId : undefined} size={36} glow={false}>
                          <ToolLogo id={tdef.id} size={20} />
                        </NodeTile>
                        <div className="min-w-0 flex-1">
                          <div className="text-sm font-semibold leading-5 text-foreground">{isWebRow && ONBOARD_WEB_SERVERS.length > 1 ? t('ux.onboarding.webServer') : toolLabel(tdef)}</div>
                          {/* One line: what is happening, else why it is here. */}
                          <div className={cn('text-xs leading-5', st === 'installed' ? 'text-success' : 'text-text-secondary')}>
                            {st === 'installed' ? (
                              t('ux2.onboarding.toolReady')
                            ) : st === 'installing' ? (
                              svcProgress
                                ? t('ux2.onboarding.toolInstallingPercent', { percent: Math.round(svcProgress.percent) })
                                : t('ux2.onboarding.toolInstalling')
                            ) : st === 'unknown' ? (
                              t('ux2.onboarding.toolChecking')
                            ) : st === 'unavailable' ? (
                              tdef.kind === 'git' ? t('settings.cli.gitLinuxMissing') : t('ux2.onboarding.toolUnavailable')
                            ) : needHere?.running ? (
                              t('ux2.onboarding.needRunning', { port: needHere.port })
                            ) : needHere?.from ? (
                              t('ux2.onboarding.needFrom', { file: needHere.from })
                            ) : isWebRow ? (
                              <Trans
                                i18nKey="ux2.onboarding.webNote"
                                values={{ host: siteAuthority((project && projectHost) || `myapp.${siteTld}`, config) }}
                                components={{ url: <bdi dir="ltr" className="font-mono [overflow-wrap:anywhere]" /> }}
                              />
                            ) : !project && toolId === 'mysql' && plan.removable.includes(toolId) ? (
                              t('ownDb.onboardingNote')
                            ) : (
                              t('ux2.onboarding.toolNotInstalled')
                            )}
                            {st === 'missing' && !needHere?.running && downloadSize(tdef) && (
                              <>
                                {' · '}
                                <bdi dir="ltr" className="whitespace-nowrap tabular-nums">
                                  {downloadSize(tdef)}
                                </bdi>
                              </>
                            )}
                          </div>
                        </div>
                        {isWebRow && ONBOARD_WEB_SERVERS.length > 1 && webServerPicker}
                        {!isWebRow && onList && st !== 'installed' && (toolVersions[tdef.id]?.length ?? 0) > 0 && (
                          <Dropdown
                            controlSize="sm"
                            ariaLabel={t('ux2.onboarding.toolVersion', { name: toolLabel(tdef) })}
                            value={pickedVersion[tdef.id] ?? ''}
                            disabled={st === 'installing'}
                            onChange={(v) => {
                              if (tdef.id === 'php') phpChosen.current = true;
                              setPickedVersion((prev) => ({ ...prev, [tdef.id]: v }));
                            }}
                            options={toolVersions[tdef.id].map((v) => ({ value: v, label: v }))}
                            className="w-28 shrink-0 text-xs tabular-nums"
                          />
                        )}
                        {st === 'installed' ? (
                          <motion.span
                            initial={{ scale: 0 }}
                            animate={{ scale: 1 }}
                            transition={POP}
                            className="flex size-7 items-center justify-center rounded-full bg-success/15 text-success"
                          >
                            <DrawnCheck size={15} delay={0.06} />
                          </motion.span>
                        ) : st === 'installing' ? (
                          <Spinner className="size-5 text-primary" />
                        ) : toolErrors[tdef.id] ? (
                          <Button size="sm" variant="outline" disabled={anyInstalling} onClick={() => void installTool(tdef)}>
                            {t('ux2.onboarding.retry')}
                          </Button>
                        ) : isWebRow && !plan.web.required && st !== 'unknown' ? (
                          <Button size="sm" variant="ghost" disabled={anyInstalling} onClick={() => setWebRemoved(true)}>
                            {t('ux2.onboarding.webRemove')}
                          </Button>
                        ) : null}
                      </div>
                      {st === 'installing' && svcProgress && (
                        // On the card's bottom edge, so the list doesn't move while it installs.
                        <motion.span
                          aria-hidden
                          className="absolute inset-x-0 bottom-0 h-0.5 origin-left bg-primary rtl:origin-right"
                          initial={{ scaleX: 0 }}
                          animate={{ scaleX: Math.min(1, svcProgress.percent / 100) }}
                          transition={GLIDE}
                        />
                      )}
                      {toolErrors[tdef.id] && (
                        <FieldError>
                          {toolErrors[tdef.id]}
                        </FieldError>
                      )}
                      {tdef.id === 'rust' && rustNeedsClt && (
                        <Callout role="status" tone="warning" className="px-3 py-2 text-xs">
                          <Trans i18nKey="svcForms.runtime.rustNoClt" components={{ code: <code dir="ltr" /> }} />
                        </Callout>
                      )}
                    </motion.li>
                  );
                })}
              </ul>
            )}

            {plan.web.wanted && !plan.web.included && (
              <div className="flex justify-center">
                <Button variant="link" size="sm" disabled={anyInstalling} onClick={() => setWebRemoved(false)}>
                  {t('ux2.onboarding.webAddBack', { name: webServerLabel(webServer) })}
                </Button>
              </div>
            )}

            {plan.web.included && rowHidden(webServer) && ONBOARD_WEB_SERVERS.length > 1 && (
              <Rise className="flex items-center justify-center gap-2.5 text-xs text-text-secondary">
                {t('ux.onboarding.webServer')}
                {webServerPicker}
              </Rise>
            )}

            <div className={cn(ONBOARD_ACTIONS, rows.length === 0 && 'flex-col-reverse justify-center gap-1.5')}>
              <Button variant="link"
                disabled={anyInstalling}
                onClick={() => skipOnboarding('install')}
              >
                {t('ux2.onboarding.skipForNow')}
              </Button>
              <div className="flex flex-wrap items-center gap-2">
                {/* Not in Skip's place: a second click there would leave the wizard. */}
                {anyInstalling && (
                  <Button variant="ghost" disabled={cancelling} onClick={() => void cancelInstalls()}>
                    {t('common.cancel')}
                  </Button>
                )}
                {anyFailed && !anyInstalling && (
                  <Button variant="ghost" onClick={() => void (project ? openProject(plan.selected.filter((id) => toolState[id] === 'installed')) : finishInstallStep())}>
                    {t('ux2.onboarding.continueWithout')}
                  </Button>
                )}
                {project ? (
                  <Button
                    variant="primary"
                    disabled={anyInstalling || requiredTools.some((tdef) => (toolState[tdef.id] ?? 'unknown') === 'unknown')}
                    onClick={() => void installAndOpenProject()}
                  >
                    {anyInstalling
                      ? t('ux2.onboarding.toolInstalling')
                      : t(allReady ? 'ux2.onboarding.projectOpen' : 'ux2.onboarding.projectInstallOpen')}
                  </Button>
                ) : allReady ? (
                  <Button variant="primary" onClick={() => void finishInstallStep()}>
                    {t('ux2.onboarding.continue')}
                    <Icon name="chevronRight" size={16} className="rtl:rotate-180" />
                  </Button>
                ) : (
                  <Button
                    variant="primary"
                    disabled={anyInstalling || nothingTicked}
                    onClick={() => void installAllAndContinue()}
                  >
                    {anyInstalling
                      ? t('ux2.onboarding.toolInstalling')
                      : requiredTools.length - readyTools <= 1
                        ? t('ux2.onboarding.installIt')
                        : t('ux2.onboarding.installAll', { n: requiredTools.length - readyTools })}
                  </Button>
                )}
              </div>
            </div>
          </div>
        )}

        </OnboardPage>
      </div>
    </div>
  );
}

// The only piece of the shell that needs `status` for rendering chrome. Kept in
// its own component so the 4s status tick re-renders THIS, not the whole route
// tree under Layout.
function PageTopBar() {
  const location = useLocation();
  const { status } = useStore();
  const { t } = useTranslation();
  if (extensionPages(location.pathname)?.ownHeader) return null;
  return <TopBar title={pageTitle(location.pathname, status, t)} />;
}

const MAIN_ID = 'main-content';

/** The first Tab stop: past the title bar and the sidebar, straight to the page. */
function SkipLink() {
  const { t } = useTranslation();
  return (
    <button
      type="button"
      onClick={() => document.getElementById(MAIN_ID)?.focus()}
      className="sr-only focus:not-sr-only focus:fixed focus:start-3 focus:top-3 focus:z-50 focus:rounded-lg focus:border focus:border-border focus:bg-surface-raised focus:px-3 focus:py-2 focus:text-sm focus:font-medium focus:text-foreground focus:outline-none focus:ring-2 focus:ring-ring/60"
    >
      {t('ux3.skipToContent')}
    </button>
  );
}

// Memoized shell: Layout re-renders on every store tick (it needs `status` for
// the splash), but the sidebar + route tree only depend on these props,
// so the memo bails and route pages re-render only when THEY consume the store.
const Shell = memo(function Shell({
  collapsed,
  onToggleSidebar,
  bootError,
}: {
  collapsed: boolean;
  onToggleSidebar: () => void;
  bootError: string | null;
}) {
  // Keeps html.vibrancy in step with main's live pushes (Settings toggle,
  // macOS "Reduce transparency" flipped while running).
  useVibrancy();
  return (
    <div className="app-shell relative flex h-screen flex-col overflow-clip bg-background">
      <SkipLink />
      <GlobalProgressBar />
      <ExtensionShell />
      <AppBackground />
      <div className="relative z-10 flex min-h-0 flex-1 flex-col">
      <TitleBar sidebarCollapsed={collapsed} onToggleSidebar={onToggleSidebar} />
      <div className="flex min-h-0 flex-1">
        <Sidebar collapsed={collapsed} />
        {/* app-pane: on a vibrant macOS window this column carries the content scrim */}
        <div className="app-pane flex min-w-0 flex-1 flex-col">
          <PageTopBar />
          {bootError && <BootErrorBanner message={bootError} />}
          <main id={MAIN_ID} tabIndex={-1} className="min-h-0 flex-1 outline-none overflow-y-auto overflow-x-hidden px-4 py-5 sm:px-6 sm:py-6">
            <PageTransition>
            <Suspense fallback={<PageFallback />}>
              <Routes>
                <Route path="/" element={<Dashboard />} />
                <Route path="/sites" element={<Sites />} />
                <Route path="/sites/:name" element={<SiteDetail />} />
                <Route path="/services" element={<ServicesLayout />}>
                  <Route index element={<Services />} />
                  <Route path=":id" element={<ServiceDetail />} />
                </Route>
                <Route path="/databases/:view?" element={<Databases />} />
                <Route path="/logs" element={<Logs />} />
                <Route path="/mailpit" element={<Mailpit />} />
                <Route path="/tools" element={<Tools />} />
                <Route path="/cron" element={<Cron />} />
                <Route path="/monitor" element={<Monitor />} />
                <Route path="/dumps" element={<Dumps />} />
                <Route path="/secrets" element={<Secrets />} />
                <Route path="/ai" element={<Ai />} />
                {/* The SSH section itself is kept alive outside the routes (KeptSsh below). */}
                <Route path="/servers" element={envkit.ssh ? null : <Navigate to="/" replace />} />
                <Route path="/files" element={<Files />} />
                {EXTENSION_ROUTES.map(({ path, Page }) => (
                  <Route key={path} path={path} element={<Page />} />
                ))}
                <Route path="/settings" element={<Settings />} />
                {/* A route nothing matches (a stale link) is not an empty page titled "Dashboard". */}
                <Route path="*" element={<Navigate to="/" replace />} />
              </Routes>
            </Suspense>
            </PageTransition>
            <KeptSsh />
          </main>
        </div>
        {/* Last in the row = inline-end edge (right in LTR, left in RTL). */}
        <PollsPanel />
      </div>
      </div>
      {/* Rendered last so its draggable regions (the Back button's app-no-drag
          hole) are evaluated after TitleBar's app-drag — Chromium computes
          -webkit-app-region in DOM order, ignoring z-index. Sits at the overlay
          tier (z-[var(--z-overlay)]) so it still paints over everything. */}
      <FirstRunOnboarding />
      <WelcomeTour />
      <AnnouncementBanner />
      <ElevationAccountNotice />
      <UpdateNotice />
      <SwitchNotice />
      <FeedbackModal />
      <StarPrompt />
      <SystemPathCleanupDialog />
    </div>
  );
});

/**
 * Usage signals from the shell: one page.view per route pattern (main
 * dedupes per session; a site name never leaves as part of a route) and the UI
 * language. Renders nothing — kept out of Layout so a navigation or a language
 * change re-renders only this.
 */
function UsageAnalytics() {
  const { pathname } = useLocation();
  const { language } = useLanguage();
  useEffect(() => {
    const route = routePattern(pathname);
    if (route) track('page.view', { route });
  }, [pathname]);
  useEffect(() => {
    try {
      envkit.analytics.setUiLanguage(language);
    } catch {
      // ignore
    }
  }, [language]);
  // Local only (not telemetry): distinct days the window was shown, for the
  // one-time recurring-support card (lib/support-prompt.ts).
  useEffect(() => {
    const record = () => {
      if (document.hidden) return;
      try {
        recordActiveDay(window.localStorage, new Date());
      } catch {
        // storage unavailable
      }
    };
    record();
    document.addEventListener('visibilitychange', record);
    return () => document.removeEventListener('visibilitychange', record);
  }, []);
  return null;
}

function Layout() {
  const navigate = useNavigate();
  const { status, bootError, autostart, config, refresh } = useStore();
  useEffect(() => envkit.window.onNavigate((route) => navigate(route)), [navigate]);
  // A Files tab dragged (or moved) here from a Files window: it opens on the Files page.
  useEffect(
    () =>
      envkit.files?.window?.onTabArrived((tab) => {
        receiveTab(tab);
        navigate('/files');
      }),
    [navigate],
  );
  // Cmd+[ / Cmd+] / Cmd+F / Cmd+R (Alt+arrows, Ctrl+F, F5 on Windows/Linux) and the macOS menu bar.
  useAppShortcuts(refresh);
  const alertToast = useToast();
  const { t: tAlert } = useTranslation();
  // An AI tool ran a command or wrote a file on a server over MCP (at most one per server
  // every 30 s, envkit-core ssh/ai.rs): one calm notice; the details are in its AI activity.
  useEffect(
    () =>
      envkit.ssh?.onAiActivity((n) => {
        const name = n.name ?? n.server;
        alertToast.info(n.tool === 'ssh_write_file' ? tAlert('ssh.ai.noticeWrite', { name, detail: n.detail }) : tAlert('ssh.ai.noticeRun', { name, detail: n.detail }));
      }),
    [alertToast, tAlert],
  );
  // Settings → Performance → Reduce visual effects: the same gates as the OS
  // "reduce motion" setting (globals.css, usePrefersReducedMotion).
  const reduceEffects = config?.general?.reduce_effects === true;
  useDocumentHiddenClass();
  useEffect(() => {
    document.documentElement.classList.toggle('reduce-effects', reduceEffects);
  }, [reduceEffects]);
  useEffect(() => {
    prefetchRoutesIdle();
  }, []);
  // Square the window's rounded corners while maximized (a maximized window fills
  // the screen, so rounded corners would leave transparent gaps at the edges).
  useEffect(
    () =>
      envkit.window.onMaximized?.((max) => {
        document.documentElement.classList.toggle('win-maximized', max);
      }),
    [],
  );
  const [collapsed, setCollapsed] = useState(() => {
    try {
      return localStorage.getItem(SIDEBAR_KEY) === '1';
    } catch {
      return false;
    }
  });
  const toggleSidebar = useCallback(() => {
    setCollapsed((prev) => {
      const next = !prev;
      try {
        localStorage.setItem(SIDEBAR_KEY, next ? '1' : '0');
      } catch {
        // ignore
      }
      return next;
    });
  }, []);

  // The splash covers the shell until the first status payload arrives (or boot
  // fails), with the live engine bootstrap message while we wait.
  const loading = status === null && bootError === null;

  return (
    <>
      <Shell collapsed={collapsed} onToggleSidebar={toggleSidebar} bootError={bootError} />
      <UsageAnalytics />
      {/* EnvKit Supporter: stored theme/icon + the panel openSupporterPanel() shows. */}
      <SupporterRuntime />
      <TabDropRing />
      <Splash loading={loading} message={autostart} />
    </>
  );
}

export function App() {
  useUnloadGuard();
  return (
    <HashRouter>
      <LeaveGuard>
        <Layout />
      </LeaveGuard>
    </HashRouter>
  );
}
