import { lazy, Suspense, useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { useVisibilityPausedInterval } from '@/lib/use-visibility-paused-interval';
import { useLocation, useNavigate, useParams, useSearchParams } from 'react-router-dom';
import { Trans, useTranslation } from 'react-i18next';

// CodeMirror is ~800 KB — keep it out of the SiteDetail route chunk so opening
// a site's Overview tab doesn't parse an editor it never shows.
const TinkerEditor = lazy(() => import('@/components/editors/TinkerEditor'));
import { Badge, Button, Callout, Empty, Field, Hint, IconButton, Input, NewDot, Panel, Section, SegmentedControl, StatusDot, StatusPill, FieldError, Textarea, Toggle } from '@/components/ui/primitives';
import { Dropdown, type DropdownOption } from '@/components/ui/Dropdown';
import { ActionBar } from '@/components/ui/ActionBar';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import { LanShareModal } from '@/components/LanShareModal';
import { cn } from '@/lib/utils';
import { Icon, type IconName } from '@/components/Icon';
import { ServiceLogo } from '@/components/ServiceLogo';
import { NodeTile } from '@/components/dashboard/NodeTile';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { revealFolderLabelKey } from '@/lib/reveal-folder';
import { prettifyError } from '@/lib/pretty-error';
import { useConfirm } from '@/lib/use-confirm';
import { mayLeaveForms, useDirtyFlag } from '@/lib/dirty-guard';
import { portBoxValid } from '@/lib/port-text';
import { useSavedDraft } from '@/lib/saved-draft';
import { trackSiteOpen } from '@/lib/analytics';
import { siteRuntime } from '@/lib/dashboard-model';
import { noteRecentSite } from '@/lib/recent-sites';
import { workerModeOffered } from '@/lib/frankenphp-worker-patch';
import { frameworkLabel, siteFrameworkOptions, siteLogoId, siteStackLabel } from '@/lib/framework';
import { phpRequirementSatisfied } from '@shared/php-requirement';
import { SiteIcon } from '@/components/SiteIcon';
import { openDevServerLog, openLogById, openOctaneLog, openSiteLog } from '@/lib/logs-helpers';
import { groupTitles } from '@/lib/site-groups';
import { runningPhp, sitePhpLabel, sitePhpOptions } from '@/lib/site-php';
import { SiteGroupModal } from '@/components/SiteGroupModal';
import { RemoveSiteModal } from '@/components/RemoveSiteModal';
import { CloneSiteModal } from '@/components/CloneSiteModal';
import { SiteAsleepControls, SiteAwakeUntil, siteWakeKey } from '@/components/SiteUsagePill';
import { SLEEP_MENU_FEATURE_ID, useSleepMenuItems } from '@/components/site-sleep-menu';
import { useMinuteNow } from '@/lib/site-usage';
import { sleepFocus } from '@/lib/sleep-focus';
import { coerceWebServer, isCaddyFamily, webServerLabel } from '../../../shared/web-server';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { recordFeatureSeen, useSeenFeature, useSeenFeatures } from '@/lib/seen-feature';
import { useShareNudge } from '@/lib/use-share-nudge';
import { headerOffersEnable } from '@/lib/site-header';
import { TinkerOutput } from '@/lib/tinker-output';
import {
  clearTinkerSession,
  loadTinkerSession,
  saveTinkerSession,
} from '@/lib/tinker-session';
import { publicSiteNames, reservedSiteNames, typedIpAddress, validateAliases, validateDomain } from '@/lib/validate';
import { SectionNav, type SectionNavGroup } from '@/components/ui/SectionNav';
import { EntityHeader } from '@/components/ui/EntityHeader';
import { SiteNotesSection } from './site-detail/SiteNotesSection';
import { SecretsPanel } from './secrets/SecretsPanel';
import { needsPublicConfirm, newPublicNames, PublicDomainConfirmModal, PublicDomainSwitch } from './site-detail/PublicDomainControls';
import { LanPortSection } from './site-detail/LanPortSection';
import { SiteAiSection } from './ai/bots/SiteAiSection';
import { BoostGuidelineCard } from './site-detail/BoostGuidelineCard';
import { Skeleton } from '@/components/ui/Skeleton';
import { DebugSection } from './site-detail/DebugSection';
import { ShareCard } from './site-detail/ShareCard';
import { EnvSection } from './site-detail/EnvSection';
import { CodeIgniterSection } from './site-detail/CodeIgniterSection';
import { BedrockSection } from './site-detail/BedrockSection';
import { GitStatusBadge } from './site-detail/GitStatusBadge';
import { GitSection } from './site-detail/GitSection';
import { OverviewLogs } from './site-detail/OverviewLogs';
import { HydeSection } from './site-detail/HydeSection';
import { ServingSection } from './site-detail/ServingSection';
import { DevServerFailure, devRestartKey, devSaveKey, devServerStarting, freeDevSaveKey, devServerState, devServerTone } from './site-detail/DevServerStatus';
import { SslSection } from './site-detail/SslSection';
import { BackupsSection } from './site-detail/BackupsSection';
import { backupTrouble, useBackupSchedule } from '@/lib/backup-schedule';
import { ProjectConfigSection } from './site-detail/ProjectConfigSection';
import { CommandEnvSection } from './site-detail/CommandEnvSection';
import { ProcessesSection } from './site-detail/ProcessesSection';
import { ProxyRoutesSection } from './site-detail/ProxyRoutesSection';
import { ScriptsSection } from './site-detail/ScriptsSection';
import { CronJobs } from '@/components/cron/CronJobs';
import { LIVE_RELOAD_ADMIN_FEATURE_ID, LiveReloadSection } from './site-detail/LiveReloadSection';
import { XdebugBreakpointsSection } from './site-detail/XdebugBreakpointsSection';
import { LaravelDevSection } from './site-detail/LaravelDevSection';
import { LaravelPrepareSection } from '@/components/LaravelSetup';
import { LaravelRustSection } from '@/components/LaravelRustSetup';
import { SiteRefusedActions, useChangeSiteFolder } from '@/components/SiteRefused';
import { PARKED_START_FEATURE, SiteStartButton, useStartHint } from '@/components/SiteStart';
import { laravelToolsAvailable } from '@/lib/laravel-tools';
import { FrankenphpWorkerSection } from './site-detail/FrankenphpWorkerSection';
import type { SiteDetail as SiteDetailData } from '@/lib/types';
import { siteDetailLoader } from './site-detail/detail-load';
import type { SiteFramework } from '@shared/ipc';
import { nextQueueWorkerLabel } from '../../../shared/queue-worker-labels';
import { copyText } from '@/lib/clipboard';
import { extensions } from '@extensions';
import { ExtensionDialogs, Part } from '@/extensions/Part';
import { useSiteMenuExtras } from '@/lib/site-menu';

type TabId =
  | 'overview'
  | 'scripts'
  | 'run'
  | 'schedule'
  | 'backups'
  | 'config'
  | 'env'
  | 'devserver'
  | 'reverb'
  | 'workers'
  | 'tinker'
  | 'debug'
  | 'rewrites'
  | 'git'
  | 'logs'
  | 'ai'
  | 'secrets'
  // An extension's section.
  | (string & {});

const SECTION_NEW_IDS = extensions.siteSections.flatMap((s) => (s.newId ? [s.newId] : []));

/** Who installed the Node a site runs on, for "→ EnvKit 26.2.0" (brand names, not translated). */
function nodeSourceLabel(from: 'nvm' | 'envkit' | 'path' | null | undefined): string {
  return from === 'envkit' ? 'EnvKit' : from === 'nvm' ? 'nvm' : 'Node';
}

/**
 * One fact in the Overview's side card: a small label over the value, with an
 * optional copy / open action. Stacked (not label | value) because the side
 * column is narrow; long paths truncate in the middle of the row with the full
 * value on hover.
 */
function FactRow({
  label,
  value,
  mono = false,
  onCopy,
  onOpen,
  openLabel,
  copyLabel,
  children,
}: {
  label: string;
  value?: string;
  mono?: boolean;
  onCopy?: () => void;
  onOpen?: () => void;
  openLabel?: string;
  copyLabel?: string;
  children?: React.ReactNode;
}) {
  return (
    <div className="group/fact flex min-w-0 flex-col gap-0.5 py-2 first:pt-0 last:pb-0">
      <dt className="text-xs text-text-muted">{label}</dt>
      <dd className="flex min-w-0 items-center gap-1.5">
        {children ?? (
          <span
            title={value}
            // A path, URL or command reads left to right in every language ("/tmp/site", not "tmp/site/").
            dir={mono ? 'ltr' : undefined}
            className={cn(
              'min-w-0 flex-1 truncate',
              mono && 'rtl:text-end',
              mono ? 'font-mono text-xs text-text-secondary' : 'text-sm text-foreground',
            )}
          >
            {value}
          </span>
        )}
        {onOpen && (
          <IconButton size="sm" label={openLabel} title={openLabel} onClick={onOpen} className="opacity-70 group-hover/fact:opacity-100">
            <Icon name="folder" size={13} />
          </IconButton>
        )}
        {onCopy && (
          <IconButton size="sm" label={copyLabel} title={copyLabel} onClick={onCopy} className="opacity-70 group-hover/fact:opacity-100">
            <Icon name="copy" size={13} />
          </IconButton>
        )}
      </dd>
    </div>
  );
}

/**
 * The header's "Asleep · 3 days" + Wake, on its own minute clock so only this
 * badge re-renders once a minute (mounted only while the site is asleep).
 */
function SiteAsleepHeader(props: { siteName: string; asleepSince?: string; onChanged?: () => void }) {
  const now = useMinuteNow();
  return <SiteAsleepControls {...props} now={now} />;
}

/** Brand colour per framework mark, for the hero tile's faint glow. */
const SITE_HUES: Record<string, string> = {
  laravel: '#ff2d20',
  wordpress: '#21759b',
  symfony: '#a0a0a0',
  php: '#777bb4',
  react: '#61dafb',
  vite: '#646cff',
  angular: '#dd0031',
  vue: '#4fc08d',
  nuxtjs: '#00dc82',
  svelte: '#ff3e00',
  node: '#5fa04e',
  python: '#3776ab',
  django: '#44b78b',
  drupal: '#0678be',
  joomla: '#f44321',
  statamic: '#ff269e',
  generic: '#e34f26',
};

/**
 * The route element, keyed by the site: going from one site straight to another (a new worktree
 * site, a link) starts a fresh page, so nothing of the first site (header, typed fields, command
 * output, a "not found") shows on the second.
 */
export function SiteDetail() {
  const { name = '' } = useParams();
  return <SiteDetailPage key={name} name={name} />;
}

function SiteDetailPage({ name }: { name: string }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const toast = useToast();
  const { runAction, isBusy } = useAction();
  const { refresh, status, config } = useStore();
  const groupOptions = useMemo(() => groupTitles(status?.sites ?? []), [status?.sites]);
  const [groupOpen, setGroupOpen] = useState(false);
  const [removeOpen, setRemoveOpen] = useState(false);
  // ⋯ → Duplicate… (new app only); the dot goes once the dialog has been opened.
  const [cloneOpen, setCloneOpen] = useState(false);
  const cloneSeen = useSeenFeature('feat-site-clone');
  const sleepSeen = useSeenFeature(SLEEP_MENU_FEATURE_ID);
  const sleepMenuItems = useSleepMenuItems();
  /** Bumped after Prepare CodeIgniter so the .env editor re-reads a just-created file. */
  const [envReload, setEnvReload] = useState(0);

  const [detail, setDetail] = useState<SiteDetailData | null>(null);
  const [notFound, setNotFound] = useState(false);
  /** Why the site could not be read (not "not found"): shown with Retry while there is no detail. */
  const [loadError, setLoadError] = useState<string | null>(null);
  // Asked before a tab with unsaved edits is left (a hook: it stays above the early returns).
  const { confirm: confirmLeave, dialog: leaveDialog } = useConfirm();
  const [artisanOut, setArtisanOut] = useState<string | null>(null);
  // A domain/alias the form refuses, shown under the field (a save's outcome is a toast).
  const [domainError, setDomainError] = useState<string | null>(null);
  // A save with a real internet name new to the site waits here for the user's confirmation.
  const [pendingDomain, setPendingDomain] = useState<{ domain: string | null; aliases: string[]; names: string[] } | null>(null);
  // The stored value, so Save doesn't pin the automatic pick (#202 review); the automatic folder
  // shows as the placeholder.
  const savedDocRoot = detail?.doc_root_custom ?? detail?.doc_root ?? '';
  const [docRoot, setDocRoot, docRootKept] = useSavedDraft(savedDocRoot, detail);
  const docRootStored = useDirtyFlag(detail !== null && docRoot.trim() !== savedDocRoot, () => setDocRoot(savedDocRoot), docRoot);
  // The domain form's boxes keep their own text; this is a copy of it (null: nothing typed, or all saved).
  const [domainText, setDomainText] = useState<string | null>(null);
  const domainEdited = domainText !== null && domainText !== JSON.stringify([detail?.hostname, (detail?.aliases ?? []).join(', ')]);
  useDirtyFlag(domainEdited, () => setDomainText(null));
  const [phpVersions, setPhpVersions] = useState<string[]>([]);
  const [tab, setTab] = useState<TabId>('overview');
  const [lanOpen, setLanOpen] = useState(false);
  // Another site opens on its Overview, not on the section the last one was on —
  // unless the link asks for Scripts (Sites list → Scripts / dev output).
  // Sites → Add existing / Clone, or the notice below: the Prepare plan is already open (#268).
  const linkState = useLocation().state as { prepare?: boolean } | null;
  const [showPrepare, setShowPrepare] = useState(linkState?.prepare === true);
  const known = detail !== null;
  useEffect(() => {
    if (known) noteRecentSite(name);
  }, [known, name]);
  const [searchParams] = useSearchParams();
  const linkTab = searchParams.get('tab');
  const linkOutput = searchParams.get('output') ?? undefined;
  useEffect(() => setTab(linkTab === 'scripts' || linkTab === 'logs' || linkTab === 'backups' ? linkTab : linkTab && extensions.siteSections.some((s) => s.id === linkTab && s.available()) ? linkTab : 'overview'), [name, linkTab, linkOutput]);
  // "New feature" dots on the Debug + Tinker tabs and the Open-in-editor action;
  // each clears once the user opens it.
  const debugSeen = useSeenFeature('feat-tab-debug');
  const tinkerSeen = useSeenFeature('feat-tab-tinker');
  const aiTabSeen = useSeenFeature('feat-tab-site-ai');
  const sectionsSeen = useSeenFeatures(SECTION_NEW_IDS);
  // Site → Secrets (the vault filtered to this site), new in 1.0.12.
  const secretsSeen = useSeenFeature('feat-site-secrets');
  // Site → Backups: the automatic backup, new in 1.0.18.
  const autoBackupSeen = useSeenFeature('feat-site-auto-backup-tab');
  const { schedule: autoBackup } = useBackupSchedule(name, { skip: !detail || Boolean(detail.isProxy) });
  const backupsTrailing = backupTrouble(autoBackup) ? (
    <span className="flex" title={t('siteDetail.backups.auto.trouble')}>
      <StatusDot state="error" />
      <span className="sr-only">{t('siteDetail.backups.auto.trouble')}</span>
    </span>
  ) : !autoBackupSeen.seen ? (
    <NewDot title={t('nav.newFeature')} />
  ) : undefined;
  const editorSeen = useSeenFeature('feat-open-in-editor');
  const enableHeaderSeen = useSeenFeature('feat-site-enable-header');
  // New in 0.33.0-beta.50 — remove after beta.52. One dot per tab that holds
  // something new; opening the tab clears it. Rewrites: Force HTTPS dropdown +
  // Proxy routes (proxy sites: Proxy routes under Run). Logs: custom log paths,
  // Combined, Search whole file. Git: remote branches, Fetch, Clean up.
  const forceHttpsSeen = useSeenFeature('feat-site-force-https');
  const proxyRoutesSeen = useSeenFeature('feat-site-proxy-routes');
  // ThinkPHP rewrite template (new after 0.33.0-beta.55).
  const thinkphpRewriteSeen = useSeenFeature('feat-site-rewrite-thinkphp');
  const siteLogsSeen = useSeenFeature('feat-site-log-sources');
  const gitBranchesSeen = useSeenFeature('feat-site-git-remote-branches');
  // Site notes on the Configuration tab (#154, new after 0.33.0-beta.56).
  const notesSeen = useSeenFeature('feat-site-notes');
  const { markSeen: markNotes } = notesSeen;
  // Change project folder on the Configuration tab (#170, new after 0.33.0-beta.59).
  const projectFolderSeen = useSeenFeature('feat-site-project-folder');
  const { markSeen: markProjectFolder } = projectFolderSeen;
  // LAN ports (#190, #276): the tab dot clears on open, the card's own dot on use.
  const lanPortSeen = useSeenFeature('feat-site-lan-ports');
  const { markSeen: markLanPort } = lanPortSeen;
  // Live reload without the WordPress dashboard.
  const liveReloadAdminSeen = useSeenFeature(LIVE_RELOAD_ADMIN_FEATURE_ID);
  const { markSeen: markLiveReloadAdmin } = liveReloadAdminSeen;
  const siteIsWordpress = detail?.framework === 'wordpress';
  const siteIsProxy = Boolean(detail?.isProxy);
  const { markSeen: markForceHttps } = forceHttpsSeen;
  const { markSeen: markProxyRoutes } = proxyRoutesSeen;
  const { markSeen: markThinkphpRewrite } = thinkphpRewriteSeen;
  const { markSeen: markSiteLogs } = siteLogsSeen;
  const { markSeen: markGitBranches } = gitBranchesSeen;
  useEffect(() => {
    if (tab === 'rewrites') {
      markForceHttps();
      markProxyRoutes();
      markThinkphpRewrite();
    } else if (tab === 'run') {
      if (siteIsProxy) markProxyRoutes();
      if (siteIsWordpress) markLiveReloadAdmin();
    } else if (tab === 'logs') markSiteLogs();
    else if (tab === 'git') markGitBranches();
    else if (tab === 'config') {
      markNotes();
      markLanPort();
      if (!siteIsProxy) markProjectFolder();
    }
  }, [tab, siteIsProxy, siteIsWordpress, markLiveReloadAdmin, markForceHttps, markProxyRoutes, markThinkphpRewrite, markSiteLogs, markGitBranches, markNotes, markProjectFolder, markLanPort]);
  // One-time "share with a public link" hint for a site that has been opened
  // at least once (lib/share-nudge.ts); bumping shareOpen opens the dialog.
  const shareNudge = useShareNudge(detail?.url, Boolean(detail) && detail?.enabled !== false);
  const menuExtras = useSiteMenuExtras();
  const [shareOpen, setShareOpen] = useState(0);
  const [nodeInfo, setNodeInfo] = useState<Awaited<
    ReturnType<typeof envkit.node.siteInfo>
  > | null>(null);
  const nodeVersionSeen = useSeenFeature('feat-site-node-version');
  const docRootSeen = useSeenFeature('feat-site-docroot-edit');

  useEffect(() => {
    void (async () => {
      try {
        setPhpVersions(await envkit.php.versions());
      } catch {
        // ignore
      }
    })();
  }, []);

  const load = useMemo(
    () =>
      siteDetailLoader(
        {
          detail: async () => (await envkit.site.detail(name)) as SiteDetailData,
          node: () => envkit.node.siteInfo(name),
        },
        {
          detail: (d) => {
            // Wake mounts with this: a slow read must not have cost it the focus it was promised.
            if (d.asleep) sleepFocus.touch(name, 'wake');
            setDetail(d);
            setNotFound(false);
            setLoadError(null);
          },
          notFound: () => setNotFound(true),
          failed: setLoadError,
          node: setNodeInfo,
        },
      ),
    [name],
  );

  // Also read when a wake ends, whichever way: the button that began it may be gone by then.
  const waking = isBusy(siteWakeKey(name));
  useEffect(() => {
    void load();
  }, [load, waking]);

  // A dev server on its way up (its start can take minutes) is read again until it runs or failed.
  // A wake is answered only after that start, and the site is awake long before.
  const devStarting = devServerStarting(name, isBusy);
  const devSettling = waking || devStarting || isBusy(devSaveKey(name, false)) || detail?.devServerStatus?.state === 'starting';
  useVisibilityPausedInterval(() => {
    if (devSettling) void load();
  }, 2000);

  // Site Node picker: nvm's versions + EnvKit's own (Services → Node.js), the
  // Default labelled with the Node that actually runs without a pin.
  const nodePicker = useMemo(() => {
    if (!nodeInfo) return null;
    const { nvmVersions, envkitVersions, nvmrc, pinFile, pinRemovable, defaultResolved, resolved } = nodeInfo;
    if (nvmVersions.length === 0 && envkitVersions.length === 0 && !nvmrc) return null;
    const byVersion = new Map<string, string[]>();
    for (const v of nvmVersions) byVersion.set(v, ['nvm']);
    for (const v of envkitVersions) byVersion.set(v, [...(byVersion.get(v) ?? []), 'EnvKit']);
    const options: DropdownOption[] = [];
    if (pinRemovable) {
      options.push({
        value: '',
        label: defaultResolved.version
          ? t('siteDetail.nodeDefaultWith', { version: defaultResolved.version })
          : t('siteDetail.nodeDefault'),
      });
    }
    for (const v of [...byVersion.keys()].sort((a, b) => b.localeCompare(a, undefined, { numeric: true }))) {
      options.push({ value: v, label: `Node ${v}`, hint: byVersion.get(v)!.join(' · ') });
    }
    // Only installed versions are offered. A pin nothing installed satisfies
    // (e.g. a committed .nvmrc "23" with only Node 26 here) stays visible as the
    // current value, marked not installed, and the hint says what runs instead.
    const pinMet = !!nvmrc && resolved.source === 'nvmrc' && !!resolved.version;
    const pinMissing = !!nvmrc && !!pinFile && !pinMet;
    if (pinMissing) {
      options.push({ value: nvmrc, label: t('siteDetail.nodePinOptionMissing', { spec: nvmrc, file: pinFile }) });
    }
    const missingHint = pinMissing
      ? resolved.dir && resolved.version
        ? t('siteDetail.nodePinMissing', { spec: nvmrc, file: pinFile, running: resolved.version })
        : t('siteDetail.nodePinMissingNone', { spec: nvmrc, file: pinFile })
      : null;
    // Default is offered only when EnvKit may remove the pin (a .nvmrc it wrote,
    // unchanged, not committed); otherwise say whose file it is.
    const lockedHint = pinRemovable
      ? null
      : nodeInfo.pinLock === 'node-version' || pinFile === '.node-version'
        ? t('siteDetail.nodePinFromNodeVersion', { version: nvmrc ?? '' })
        : nodeInfo.pinLock === 'tracked'
          ? t('siteDetail.nodePinTracked', { spec: nvmrc ?? '' })
          : t('siteDetail.nodePinHandWritten', { spec: nvmrc ?? '' });
    // A met prefix pin ("22") shows as the version it runs ("Node 22.11.0").
    const value = pinMet ? resolved.version! : (nvmrc ?? '');
    return { value, options, lockedHint, missingHint };
  }, [nodeInfo, t]);

  // The header Wake button unmounts once the user's own Wake lands (the
  // detail re-loads): hand focus to the header's primary control.
  const openSiteRef = useRef<HTMLButtonElement>(null);
  const startHintId = useId();
  const startHint = useStartHint();
  const awake = detail ? detail.asleep !== true : null;
  useEffect(() => {
    if (awake && sleepFocus.consume(name, 'awake')) openSiteRef.current?.focus();
  }, [awake, name]);

  if (notFound) return <Empty>{t('siteDetail.notFound')}</Empty>;
  const changeFolder = useChangeSiteFolder(name, detail?.root ?? '', load);

  if (!detail && loadError) {
    return (
      <Empty
        tone="danger"
        action={
          <Button size="sm" variant="outline" onClick={() => void load()}>
            {t('common.retry')}
          </Button>
        }
      >
        {t('common.loadFailed', { reason: loadError })}
      </Empty>
    );
  }
  if (!detail) {
    // Initial-load skeleton mirroring the real layout (header → actions →
    // tabs → cards) instead of a bare "Loading…" line.
    return (
      <div role="status" aria-label={t('siteDetail.loading')} className="flex flex-col gap-5">
        <Skeleton className="h-4 w-14" />
        <div className="flex items-start gap-3.5">
          <Skeleton className="size-12 rounded-xl" />
          <div className="flex flex-col gap-2.5">
            <Skeleton className="h-7 w-64" />
            <Skeleton className="h-5 w-80 max-w-full" />
          </div>
        </div>
        <div className="flex flex-wrap gap-2">
          <Skeleton className="h-8 w-28" />
          <Skeleton className="h-8 w-28" />
          <Skeleton className="h-8 w-32" />
          <Skeleton className="h-8 w-28" />
        </div>
        <Skeleton className="h-9 w-full max-w-md" />
        <Skeleton className="h-36 w-full rounded-xl" />
        <Skeleton className="h-52 w-full rounded-xl" />
      </div>
    );
  }

  const isLaravel = detail.framework === 'laravel';
  // Laravel dev, Octane and Reverb also need artisan (the daemon refuses them without it).
  const laravelTools = laravelToolsAvailable(detail);
  const isNode = Boolean(detail.isNode);
  // A reverse-proxy site has nothing on disk: no PHP, env, debug, rewrites or git.
  const isProxy = Boolean(detail.isProxy);
  // A Laravel for Rust / Go app is a compiled binary run by `laravel dev`: PHP plays no part in it.
  const laravelRuntime = detail.framework === 'laravel-rust' ? 'Rust' : detail.framework === 'laravel-go' ? 'Go' : null;
  const isLaravelRust = laravelRuntime !== null;
  // Plain files: PHP and Node play no part, so Overview leaves them out (PHP stays in Configuration).
  const isStatic = siteRuntime(detail) === 'static';
  // Project-based PHP reminder: which PHP this site really runs on (pinned or the
  // stack default) vs what its composer.json asks for.
  const defaultPhp = status?.bundledServices?.find((b) => b.id === 'php')?.installedVersion;
  const effectivePhp = runningPhp(detail, defaultPhp);
  // Set to a version that was uninstalled: a line says what the site runs on instead.
  const phpMissing = detail.php_missing ? detail.php_version : undefined;
  const phpMissingHint = phpMissing && defaultPhp && <Hint className="text-warning">{t('siteDetail.phpMissing', { version: phpMissing, fallback: defaultPhp })}</Hint>;
  const phpReminder = (() => {
    const stack = detail.stack;
    if (isLaravelRust || !stack || stack.id === 'static' || !effectivePhp) return null;
    const requirement = stack.phpRequirement;
    const unmet = phpRequirementSatisfied(requirement, effectivePhp) === false;
    if (unmet) {
      return {
        unmet: true,
        text: t('siteDetail.phpReminderUnmet', { stack: stack.label, requirement, version: effectivePhp }),
      };
    }
    if (!detail.php_version) {
      return {
        unmet: false,
        text: requirement
          ? t('siteDetail.phpReminderDefault', { stack: stack.label, requirement, version: effectivePhp })
          : t('siteDetail.phpReminderDefaultNoReq', { stack: stack.label, version: effectivePhp }),
      };
    }
    return null;
  })();
  const dsState = devServerState(detail.devServerStatus, devStarting);
  // An extension's sections: none for a proxy site, nor for a folder that can't be a site.
  const extraSections = isProxy || detail.not_ready === 'refused' ? [] : extensions.siteSections.filter((s) => s.available());
  const activeTab: TabId =
    (tab === 'devserver' && !isNode) ||
    (tab === 'reverb' && !isLaravel) ||
    (tab === 'workers' && !isLaravel) ||
    (tab === 'tinker' && !isLaravel) ||
    (tab === 'env' && (isNode || isProxy || isStatic)) ||
    (tab === 'debug' && (isNode || isProxy || isStatic)) ||
    (extensions.siteSections.some((s) => s.id === tab) && !extraSections.some((s) => s.id === tab)) ||
    ((tab === 'rewrites' || tab === 'git' || tab === 'scripts' || tab === 'schedule' || tab === 'backups') &&
      isProxy)
      ? 'overview'
      : tab;
  // Auto-park found it and nobody has pressed Start: one wording for it all over the page.
  const notStarted = detail.not_ready === 'start' && !detail.asleep && detail.enabled !== false;
  // Its folder can't be a site: not served, and nothing here offers to start, prepare or share it.
  const refused = detail.not_ready === 'refused';
  // Overview "at a glance": what the site runs, each row opening its page.
  const onOff = (on: boolean | undefined) => (
    <StatusPill state={on ? 'running' : 'muted'}>
      {on ? t('siteDetail.glance.on') : t('siteDetail.glance.off')}
    </StatusPill>
  );
  const countValue = (n: number) => (
    <span className="shrink-0 text-xs tabular-nums text-text-muted">{n > 0 ? n : t('siteDetail.glance.none')}</span>
  );
  const glanceRows: { key: string; label: string; icon: IconName; tab: TabId; value: React.ReactNode }[] = [
    ...(isNode
      ? [
          {
            key: 'devserver',
            label: t('siteDetail.glance.devServer'),
            icon: 'play' as IconName,
            tab: 'run' as TabId,
            value: refused ? (
              <StatusPill state="error">{t('sites.refused.status')}</StatusPill>
            ) : notStarted ? (
              <StatusPill state="muted">{t('sites.notReady.start')}</StatusPill>
            ) : (
              <StatusPill state={devServerTone(dsState)}>
                {t(`siteDetail.state.${dsState}`)}
              </StatusPill>
            ),
          },
        ]
      : []),
    ...(isLaravel
      ? [
          { key: 'scheduler', label: t('siteDetail.glance.scheduler'), icon: 'clock' as IconName, tab: 'run' as TabId, value: onOff(detail.scheduler?.enabled) },
          {
            key: 'workers',
            label: t('siteDetail.glance.workers'),
            icon: 'layers' as IconName,
            tab: 'run' as TabId,
            value: countValue((detail.queue_workers ?? []).filter((w) => w.enabled !== false).length),
          },
        ]
      : []),
    ...(!isProxy
      ? [
          {
            key: 'processes',
            label: t('siteDetail.glance.processes'),
            icon: 'server' as IconName,
            tab: 'run' as TabId,
            value: countValue((detail.processes ?? []).filter((p) => p.enabled !== false).length),
          },
          { key: 'scripts', label: t('siteDetail.nav.scripts'), icon: 'terminal' as IconName, tab: 'scripts' as TabId, value: null },
          { key: 'schedule', label: t('siteDetail.nav.schedule'), icon: 'clock' as IconName, tab: 'schedule' as TabId, value: null },
        ]
      : []),
    ...(!isNode && !isProxy && !isStatic
      ? [{ key: 'env', label: t('siteDetail.tabEnv'), icon: 'code' as IconName, tab: 'env' as TabId, value: null }]
      : []),
    { key: 'logs', label: t('siteDetail.nav.logs'), icon: 'log', tab: 'logs', value: null },
    ...(!isProxy
      ? [{ key: 'backups', label: t('siteDetail.nav.backups'), icon: 'download' as IconName, tab: 'backups' as TabId, value: null }]
      : []),
  ];

  // The page's own menu (like Services): a one-screen Overview, then each
  // area on its own short page instead of one endless scroll.
  const navGroups: { label?: string; items: { id: TabId; label: string; icon: IconName; trailing?: React.ReactNode }[] }[] = [
    {
      items: [
        { id: 'overview', label: t('siteDetail.tabOverview'), icon: 'navDashboard' },
        ...extraSections.map((s) => ({ id: s.id, label: t(s.labelKey), icon: s.icon, trailing: s.newId && !sectionsSeen.seen.includes(s.newId) ? <NewDot title={t('nav.newFeature')} /> : undefined })),
      ],
    },
    {
      label: t('siteDetail.nav.groupRun'),
      items: [
        ...(!isProxy ? [{ id: 'scripts' as TabId, label: t('siteDetail.nav.scripts'), icon: 'terminal' as const }] : []),
        {
          id: 'run',
          label: isNode ? t('siteDetail.nav.backgroundNode') : t('siteDetail.nav.background'),
          icon: 'layers',
          trailing: (isProxy && !proxyRoutesSeen.seen) || (siteIsWordpress && !liveReloadAdminSeen.seen) ? <NewDot title={t('nav.newFeature')} /> : undefined,
        },
        ...(!isProxy ? [{ id: 'schedule' as TabId, label: t('siteDetail.nav.schedule'), icon: 'clock' as const }] : []),
      ],
    },
    {
      label: t('siteDetail.nav.groupDevelop'),
      items: [
        ...(!isNode && !isProxy && !isStatic ? [{ id: 'env' as TabId, label: t('siteDetail.tabEnv'), icon: 'code' as const }] : []),
        ...(isLaravel
          ? [
              {
                id: 'tinker' as TabId,
                label: t('siteDetail.tabTinker'),
                icon: 'sparkles' as const,
                trailing: !tinkerSeen.seen ? <NewDot title={t('nav.newFeature')} /> : undefined,
              },
            ]
          : []),
        ...(!isNode && !isProxy && !isStatic
          ? [
              {
                id: 'debug' as TabId,
                label: t('siteDetail.tabDebug'),
                icon: 'lightning' as const,
                trailing: !debugSeen.seen ? <NewDot title={t('nav.newFeature')} /> : undefined,
              },
            ]
          : []),
        {
          id: 'logs',
          label: t('siteDetail.nav.logs'),
          icon: 'log',
          trailing: !siteLogsSeen.seen ? <NewDot title={t('nav.newFeature')} /> : undefined,
        },
        // AI bots for this site (pages/ai/bots).
        ...(!isProxy
          ? [{ id: 'ai' as TabId, label: t('ai.bots.site.nav'), icon: 'sparkles' as const, trailing: !aiTabSeen.seen ? <NewDot title={t('nav.newFeature')} /> : undefined }]
          : []),
      ],
    },
    {
      label: t('siteDetail.nav.groupSettings'),
      items: [
        {
          id: 'config',
          label: t('siteDetail.tabConfig'),
          icon: 'settings',
          trailing:
            !notesSeen.seen || !lanPortSeen.seen || (!projectFolderSeen.seen && !siteIsProxy) ? (
              <NewDot title={t('nav.newFeature')} />
            ) : undefined,
        },
        ...(!isProxy
          ? [
              {
                id: 'rewrites' as TabId,
                label: t('siteDetail.tabRewrites'),
                icon: 'server' as const,
                trailing:
                  !forceHttpsSeen.seen || !proxyRoutesSeen.seen || !thinkphpRewriteSeen.seen ? <NewDot title={t('nav.newFeature')} /> : undefined,
              },
            ]
          : []),
        ...(!isProxy
          ? [
              {
                id: 'git' as TabId,
                label: t('siteDetail.tabGit'),
                icon: 'gitBranch' as const,
                trailing: !gitBranchesSeen.seen ? <NewDot title={t('nav.newFeature')} /> : undefined,
              },
            ]
          : []),
        ...(envkit.secrets
          ? [{ id: 'secrets' as TabId, label: t('secrets.siteTab'), icon: 'lock' as const, trailing: !secretsSeen.seen ? <NewDot title={t('nav.newFeature')} /> : undefined }]
          : []),
        ...(!isProxy ? [{ id: 'backups' as TabId, label: t('siteDetail.nav.backups'), icon: 'download' as const, trailing: backupsTrailing }] : []),
      ],
    },
  ];
  // A tab's form is unmounted when its tab is left: ask before unsaved edits go.
  const selectTab = async (id: TabId) => {
    if (id !== activeTab && !(await mayLeaveForms(confirmLeave, t))) return;
    if (id === 'debug') debugSeen.markSeen();
    if (id === 'tinker') tinkerSeen.markSeen();
    if (id === 'ai') aiTabSeen.markSeen();
    if (id === 'secrets') secretsSeen.markSeen();
    if (id === 'backups') autoBackupSeen.markSeen();
    const extra = extensions.siteSections.find((s) => s.id === id);
    if (extra?.newId) sectionsSeen.markSeen(extra.newId);
    setTab(id);
  };

  const openUrl = () =>
    runAction({
      key: `open-${name}`,
      label: t('siteDetail.openSite'),
      successToast: false,
      run: () => {
        trackSiteOpen(detail.framework, detail.url);
        return envkit.shell.openExternal(detail.url);
      },
    });

  const openEditor = () => {
    editorSeen.markSeen();
    void runAction({
      key: `editor-${name}`,
      label: t('siteDetail.openInEditor'),
      successToast: false,
      run: () => envkit.site.openInEditor(name),
    });
  };
  const openTerminal = () =>
    void runAction({
      key: `terminal-${name}`,
      label: t('siteDetail.openTerminal'),
      successToast: false,
      run: () => envkit.site.terminal(name),
    });
  const openFolder = () =>
    void runAction({
      key: `explorer-${name}`,
      label: t(revealFolderLabelKey(envkit.platform)),
      successToast: false,
      run: () => envkit.site.openInExplorer(name),
    });

  const copyUrl = () =>
    runAction({
      key: `copy-${name}`,
      successMessage: t('sites.urlCopied'),
      run: async () => {
        if (!(await copyText(detail.url))) throw new Error(t('sites.copyFailed'));
      },
    });

  const toggleFavorite = () =>
    runAction({
      key: `site-fav-detail-${name}`,
      label: detail.favorite ? t('siteDetail.unfavoriteSite') : t('siteDetail.favoriteSite'),
      successToast: false,
      run: async () => {
        await envkit.sitesActions.setFavorite(name, !detail.favorite);
        await refresh();
        await load();
      },
    });

  const runArtisan = (args: string[]) => {
    // Output shows above the scripts list.
    setTab('scripts');
    return runAction({
      key: `artisan-${name}-${args.join('-')}`,
      label: args.length ? `artisan ${args.join(' ')}` : 'artisan',
      run: async () => {
        setArtisanOut(t('siteDetail.running'));
        const text = await envkit.site.artisan(name, args);
        setArtisanOut(text);
      },
    });
  };

  const setSiteEnabled = (checked: boolean) =>
    void runAction({
      key: `site-enabled-${name}`,
      label: checked ? t('siteDetail.enableSite') : t('siteDetail.disableSite'),
      successMessage: checked ? t('siteDetail.siteEnabled') : t('siteDetail.siteDisabled'),
      run: async () => {
        await envkit.sitesActions.setEnabled(name, checked);
        await refresh();
        await load();
      },
    });

  const submitDomain = (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const data = new FormData(e.currentTarget);
    const rawDomain = String(data.get('domain') ?? '').trim();
    const rawAliases = String(data.get('aliases') ?? '');
    const ip = typedIpAddress([rawDomain, ...rawAliases.split(',')]);
    if (ip) {
      setDomainError(t('siteDetail.ipDomain', { address: ip, tab: t('siteDetail.tabConfig'), section: t('siteDetail.lanPort.title') }));
      return;
    }
    const validationErr = validateDomain(rawDomain) || validateAliases(rawAliases);
    if (validationErr) {
      setDomainError(validationErr);
      return;
    }
    // A domain EnvKit itself needs (github.com, nodejs.org, …): envkitd refuses it; say why here.
    const reserved = reservedSiteNames(rawDomain, rawAliases.split(','), config?.general?.tld || 'test');
    if (reserved.length > 0) {
      setDomainError(t('siteDetail.reservedDomain', { names: reserved.join(', ') }));
      return;
    }
    setDomainError(null);
    const domain =
      !rawDomain || rawDomain.toLowerCase() === detail.defaultHostname.toLowerCase() ? null : rawDomain;
    const aliases = rawAliases
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean);
    // A real internet name (shop.com) hides the real website on this computer: asked first.
    const tld = config?.general?.tld || 'test';
    const had = detail.publicNames ?? publicSiteNames(detail.hostname, detail.aliases ?? [], tld);
    const fresh = newPublicNames(had, publicSiteNames(domain ?? detail.defaultHostname, aliases, tld));
    if (fresh.length > 0) {
      setPendingDomain({ domain, aliases, names: fresh });
      return;
    }
    saveDomain(domain, aliases);
  };

  const saveDomain = (domain: string | null, aliases: string[], allowPublic?: boolean) =>
    void runAction({
      key: `site-domain-${name}`,
      label: t('siteDetail.saveDomain'),
      successToast: false,
      run: async () => {
        try {
          await envkit.sitesActions.setDomain(name, domain, aliases, allowPublic);
        } catch (err) {
          // envkitd judged a name public that this window took for a local one: ask, then save again.
          if (allowPublic === undefined && needsPublicConfirm(err)) {
            const tld = config?.general?.tld || 'test';
            const names = publicSiteNames(domain ?? detail.defaultHostname, aliases, tld);
            setPendingDomain({ domain, aliases, names: names.length > 0 ? names : [domain ?? '', ...aliases].filter(Boolean) });
            return;
          }
          throw err;
        }
        // Text typed while the save ran is not saved yet.
        setDomainText((now) => (now === domainText ? null : now));
        toast.success(t('siteDetail.domainSaved'));
        await refresh();
        await load();
      },
    });

  return (
    <div className="flex flex-col gap-5">
      {leaveDialog}
      <EntityHeader
        back={{ to: '/sites', label: t('nav.sites') }}
        logo={
          <NodeTile hue={SITE_HUES[siteLogoId(detail)]} size={52}>
            <SiteIcon site={detail} size={28} />
          </NodeTile>
        }
        title={detail.hostname}
        status={
          <>
            {detail.enabled === false ? (
              <StatusPill state="muted">{t('sites.disabled')}</StatusPill>
            ) : refused ? (
              <StatusPill state="error">{t('sites.refused.status')}</StatusPill>
            ) : notStarted ? (
              <StatusPill state="muted">{t('sites.notReady.start')}</StatusPill>
            ) : isNode ? (
              <StatusPill state={devServerTone(dsState)}>
                {t(`siteDetail.state.${dsState}`)}
              </StatusPill>
            ) : (
              <StatusPill state="running">{t('siteDetail.badgeEnabled')}</StatusPill>
            )}
          </>
        }
        subtitle={
          <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1.5">
            <Button variant="link" size="sm" onClick={openUrl} className="min-w-0 shrink font-mono [&>span]:min-w-0" dir="ltr" title={detail.url}>
              <span className="truncate">{detail.url}</span>
            </Button>
            <button
              type="button"
              onClick={() => void copyUrl()}
              aria-label={t('sites.copyUrl')}
              title={t('sites.copyUrl')}
              className="-ms-1 rounded p-0.5 text-text-muted transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
            >
              <Icon name="copy" size={12} />
            </button>
            <span aria-hidden>·</span>
            <span>{siteStackLabel(detail, t)}</span>
            {detail.group && (
              <>
                <span aria-hidden>·</span>
                <span className="inline-flex max-w-48 items-center gap-1">
                  <Icon name="folder" size={12} className="shrink-0" />
                  <span className="truncate">{detail.group}</span>
                </span>
              </>
            )}
            <GitStatusBadge name={name} />
            {detail.asleep && (
              <SiteAsleepHeader siteName={name} asleepSince={detail.asleep_since} onChanged={load} />
            )}
            {!detail.asleep && detail.resleep && detail.wake_until && (
              <SiteAwakeUntil siteName={name} until={detail.wake_until} onChanged={load} />
            )}
          </div>
        }
        actions={
          <>
            <IconButton
              size="sm"
              tone="primary"
              title={detail.favorite ? t('sites.unfavorite') : t('sites.favorite')}
              onClick={toggleFavorite}
            >
              <Icon name={detail.favorite ? 'starFilled' : 'star'} />
            </IconButton>
            {/* Not the folder icon: that one means "show in file manager" two rows down. */}
            <IconButton size="sm" label={t('sites.groups.moveTo')} title={t('sites.groups.moveTo')} onClick={() => setGroupOpen(true)}>
              <Icon name="layers" />
            </IconButton>
            {headerOffersEnable(detail) && (
              // The dot sits beside the filled button: inside, the accent dot on the primary fill
              // had almost no contrast.
              <span className="inline-flex items-center gap-1.5">
                <Button
                  variant="primary"
                  size="sm"
                  busy={isBusy(`site-enabled-${name}`)}
                  onClick={() => {
                    enableHeaderSeen.markSeen();
                    setSiteEnabled(true);
                  }}
                >
                  <Icon name="play" />
                  <span>{t('siteDetail.enableSite')}</span>
                </Button>
                {!enableHeaderSeen.seen && <NewDot title={t('nav.newFeature')} />}
              </span>
            )}
            <Button ref={openSiteRef} variant={headerOffersEnable(detail) || notStarted ? 'outline' : 'primary'} size="sm" onClick={openUrl}>
              <Icon name="external" />
              <span>{t('siteDetail.openSite')}</span>
            </Button>
          </>
        }
        meta={[
          {
            key: 'version',
            label: t('databases.version'),
            value: isProxy
              ? null
              : isLaravelRust
                ? laravelRuntime
                : isNode
                ? nodeInfo?.resolved.version
                  ? `Node ${nodeInfo.resolved.version}`
                  : null
                : effectivePhp && !isStatic
                  ? `PHP ${effectivePhp}`
                  : null,
          },
        ]}
        footer={
          <>
            <div className="border-t border-border/60 bg-background/20 px-4 py-2.5">
              {/* Same rule for every button: icon + label. The four everyday
                  actions and Share stay visible; everything else lives in "More". */}
              <div className="flex flex-wrap items-center gap-2">
                {!isProxy && (
                  <>
                    <Button size="sm" onClick={openEditor}>
                      <Icon name="code" size={14} />
                      {t('siteDetail.openInEditor')}
                      {!editorSeen.seen && <NewDot title={t('nav.newFeature')} />}
                    </Button>
                    <Button size="sm" onClick={openTerminal}>
                      <Icon name="terminal" size={14} />
                      {t('siteDetail.hero.terminal')}
                    </Button>
                    <Button size="sm" onClick={openFolder}>
                      <Icon name="folder" size={14} />
                      {t(revealFolderLabelKey(envkit.platform))}
                    </Button>
                  </>
                )}
                {!refused && (
                  <ShareCard key={name} name={name} showLan={false} openSignal={shareOpen} linksNote={detail?.shareLinksNote ?? null} serving={detail?.dev_server?.mode} />
                )}
                <OverflowMenu
                  label={t('siteDetail.hero.more')}
                  size="sm"
                  className="ms-auto"
                  onOpen={menuExtras.onOpen}
                  items={[
                    { id: 'copy-url', label: t('sites.copyUrl'), icon: 'copy', onSelect: () => void copyUrl() },
                    ...(refused ? [] : [{ id: 'lan', label: t('siteDetail.hero.lan'), icon: 'language' as const, onSelect: () => setLanOpen(true) }]),
                    ...sleepMenuItems(detail, { isNew: !sleepSeen.seen, onUsed: sleepSeen.markSeen, onSlept: () => void load() }),
                    ...(envkit.siteClone && !isProxy && !refused
                      ? [
                          {
                            id: 'duplicate',
                            label: t('sites.cloneDialog.menu'),
                            icon: 'duplicate' as const,
                            newDot: cloneSeen.seen ? undefined : t('nav.newFeature'),
                            onSelect: () => {
                              cloneSeen.markSeen();
                              setCloneOpen(true);
                            },
                          },
                        ]
                      : []),
                    ...(isLaravel && detail.hasArtisan
                      ? [
                          {
                            id: 'tinker',
                            label: t('siteDetail.tinker'),
                            icon: 'sparkles' as const,
                            onSelect: () =>
                              void runAction({
                                key: `tinker-${name}`,
                                label: t('siteDetail.openTinker'),
                                successToast: false,
                                run: () => envkit.site.tinker(name),
                              }),
                          },
                          { id: 'clear-caches', label: t('siteDetail.hero.clearCaches'), icon: 'clear' as const, onSelect: () => runArtisan(['optimize:clear']) },
                          { id: 'optimize', label: t('siteDetail.optimize'), icon: 'lightning' as const, onSelect: () => runArtisan(['optimize']) },
                          ...(detail.laravelLogId
                            ? [
                                {
                                  id: 'laravel-log',
                                  label: t('siteDetail.laravelLog'),
                                  icon: 'log' as const,
                                  onSelect: () =>
                                    void runAction({
                                      key: `site-log-${name}`,
                                      successToast: false,
                                      run: async () => {
                                        if (!(await openSiteLog(name))) toast.info(t('siteDetail.noLaravelLog'));
                                      },
                                    }),
                                },
                              ]
                            : []),
                        ]
                      : []),
                    ...(refused ? [] : menuExtras.items({ name, isProxy }, (id) => void selectTab(id))),
                  ]}
                />
              </div>
              <CloneSiteModal
                site={cloneOpen ? { name } : null}
                onClose={() => setCloneOpen(false)}
                onCloned={async (result) => {
                  await refresh();
                  navigate(`/sites/${encodeURIComponent(result.name)}`);
                }}
              />
              <LanShareModal open={lanOpen} onClose={() => setLanOpen(false)} siteName={name} onLanPortSaved={() => void load()} />
              <ExtensionDialogs />
            </div>
          </>
        }
      />

      <SiteGroupModal
        open={groupOpen}
        onClose={() => setGroupOpen(false)}
        site={{ name, group: detail.group }}
        groups={groupOptions}
        onChanged={load}
      />

      <RemoveSiteModal
        site={removeOpen ? { name: detail.name, root: detail.root } : null}
        onClose={() => setRemoveOpen(false)}
        onRemoved={async () => {
          navigate('/sites');
          await refresh();
        }}
      />

      {/* Quick actions, grouped: site-level (URL/share) then development tools.
          All buttons stay secondary — the header's "Open site" is the one
          primary action on the page. One line always: when it doesn't fit, the
          least-used actions go icon-only, then into the ⋯ menu. */}

      {/* Feature discovery: a one-time callout that points devs at the new Debug
          tab and opens it. Clears (and never returns) once acted on or dismissed. */}
      {/* One callout at a time: the share hint (shown once per site) wins over
          the Debug one, which comes back on the next visit. Quiet surface —
          a suggestion, not an alert. */}
      {shareNudge.visible && !refused && (
        <Callout
          tone="info"
          title={t('siteDetail.shareNudge.title')}
          onDismiss={shareNudge.dismiss}
          dismissLabel={t('common.dismiss')}
          actions={
            <Button
              size="sm"
              onClick={() => {
                shareNudge.accept();
                setShareOpen((n) => n + 1);
              }}
            >
              {t('siteDetail.shareOnline')}
            </Button>
          }
        >
          {t('siteDetail.shareNudge.body')}
        </Callout>
      )}

      {!refused && !shareNudge.visible && !isNode && !isStatic && !debugSeen.seen && activeTab !== 'debug' && (
        <Callout
          tone="info"
          title={t('siteDetail.debug.calloutTitle')}
          onDismiss={() => debugSeen.markSeen()}
          dismissLabel={t('common.dismiss')}
          actions={
            <Button
              size="sm"
              onClick={() => {
                debugSeen.markSeen();
                setTab('debug');
              }}
            >
              {t('siteDetail.debug.calloutOpen')}
            </Button>
          }
        >
          {t('siteDetail.debug.calloutBody')}
        </Callout>
      )}

      {refused && (
        <Callout
          tone="warning"
          role="status"
          title={t('siteDetail.notReady.refused', { host: detail.hostname })}
          actions={<SiteRefusedActions siteName={name} root={detail.root} onChanged={load} onRemove={() => setRemoveOpen(true)} />}
        >
          {detail.refused_why && <bdi className="[overflow-wrap:anywhere]">{detail.refused_why}</bdi>}
        </Callout>
      )}

      {/* Nothing answers at its address yet (#268): Overview has Prepare on top, every other section leads there. */}
      {notStarted && (
        <Callout
          tone="info"
          role="status"
          title={t('siteDetail.notReady.start', { host: detail.hostname })}
          actions={<SiteStartButton siteName={name} onChanged={load} onUsed={() => recordFeatureSeen(PARKED_START_FEATURE)} primary describedBy={startHintId} />}
        >
          <span id={startHintId}>
            {t('sites.parked.hint')} {startHint}
          </span>
        </Callout>
      )}
      {detail.not_ready && !refused && detail.not_ready !== 'start' && !detail.asleep && detail.enabled !== false && activeTab !== 'overview' && (
        <Callout
          tone="warning"
          role="status"
          title={t(`siteDetail.notReady.${detail.not_ready}`, { host: detail.hostname })}
          actions={
            <Button
              size="sm"
              variant="primary"
              onClick={() => {
                setShowPrepare(true);
                void selectTab('overview');
              }}
            >
              <Icon name="tools" size={14} />
              <span>{t('siteDetail.hyde.prepare')}</span>
            </Button>
          }
        >
          {t('siteDetail.notReady.body')}
        </Callout>
      )}

      {/* Side menu + the selected page. One short page at a time. */}
      <div className="@container">
        <div className="grid grid-cols-1 items-start gap-5 @3xl:grid-cols-[12rem_minmax(0,1fr)]">
          <aside className="min-w-0 @3xl:sticky @3xl:top-0">
            <SectionNav
              wrap
              label={t('siteDetail.nav.label')}
              groups={navGroups.map((g): SectionNavGroup<TabId> => ({
                label: g.label,
                items: g.items.map((i) => ({ ...i, icon: <Icon name={i.icon} size={15} /> })),
              }))}
              active={activeTab}
              onSelect={selectTab}
            />
          </aside>
          <div key={activeTab} className="pane-in flex min-w-0 flex-col gap-5">
      {activeTab === 'overview' && (
        <div className="@container flex flex-col gap-5">
          {!refused && isLaravel && <LaravelPrepareSection name={name} compact onPrepared={load} />}
          {!refused && detail.framework === 'laravel-rust' && <LaravelRustSection key={`rust-${showPrepare}`} name={name} startOpen={showPrepare} onChanged={load} />}
          {!refused && detail.framework === 'laravel-go' && <LaravelRustSection key={`go-${showPrepare}`} name={name} lang="go" startOpen={showPrepare} onChanged={load} />}
          {!refused && detail.framework === 'hyde' && !!envkit.sitesActions.prepareHyde && <HydeSection name={name} detail={detail} onChanged={load} />}
          <div className="grid grid-cols-1 items-start gap-5 @2xl:grid-cols-2">
            {/* The site at a glance: stack, runtime picker, where it lives. */}
            <Panel className="p-4">
              <div className="flex items-center gap-3">
                <span className="flex size-10 shrink-0 items-center justify-center rounded-xl bg-surface-raised ring-1 ring-inset ring-border">
                  <SiteIcon site={detail} size={22} />
                </span>
                <div className="min-w-0">
                  <h2 className="truncate text-sm font-semibold text-foreground">{siteStackLabel(detail, t)}</h2>
                  <p className="truncate text-xs text-text-muted">
                    {isProxy
                      ? frameworkLabel(detail.framework, t)
                      : isLaravelRust
                        ? laravelRuntime
                        : isNode
                        ? nodeInfo?.resolved.version
                          ? `Node ${nodeInfo.resolved.version}`
                          : 'Node.js'
                        : isStatic
                          ? t('dashboard.lane.static')
                          : sitePhpLabel(detail, t)}
                  </p>
                </div>
              </div>

              {!isNode && !isProxy && !isLaravelRust && !isStatic && (
                <div className="mt-4 flex flex-col gap-1.5">
                  <span className="text-xs text-text-muted">{t('siteDetail.phpVersionLabel')}</span>
                  <Dropdown
                    className="w-full"
                    ariaLabel={t('siteDetail.phpVersionAria')}
                    value={detail.php_version ?? ''}
                    options={sitePhpOptions(detail, phpVersions, t)}
                    onChange={(v) =>
                      runAction({
                        key: `site-php-ov-${name}`,
                        label: t('siteDetail.setPhpVersion'),
                        successToast: false,
                        run: async () => {
                          await envkit.sitesActions.setPhpVersion(name, v || null);
                          await refresh();
                          await load();
                        },
                      })
                    }
                  />
                  {phpMissingHint}
                  {phpReminder && !phpMissing && (
                    <Hint className={phpReminder.unmet ? 'text-warning' : undefined}>{phpReminder.text}</Hint>
                  )}
                  <Button
                    busy={isBusy(`run-dev-${name}`)}
                    size="sm"
                    variant="outline"
                    className="mt-1.5 w-full"
                    onClick={() =>
                      runAction({
                        key: `run-dev-${name}`,
                        successToast: false,
                        run: () => envkit.site.devTerminal(name),
                      })
                    }
                    title={t('siteDetail.runDevHint')}
                  >
                    <Icon name="play" size={13} />
                    {t('siteDetail.runDev')}
                  </Button>
                </div>
              )}

              {!isProxy && nodePicker && (!isStatic || nodeInfo?.nvmrc) && (
                <div className="mt-4 flex flex-col gap-1.5">
                  <span className="flex items-center gap-1.5 text-xs text-text-muted">
                    {t('siteDetail.nodeVersionLabel')}
                    {!nodeVersionSeen.seen && <NewDot title={t('nav.newFeature')} />}
                  </span>
                  <Dropdown
                    className="w-full"
                    ariaLabel={t('siteDetail.nodeVersionAria')}
                    value={nodePicker.value}
                    options={nodePicker.options}
                    onChange={(v) => {
                      nodeVersionSeen.markSeen();
                      void runAction({
                        key: `site-node-${name}`,
                        label: t('siteDetail.setNodeVersion'),
                        successToast: false,
                        run: async () => {
                          setNodeInfo(await envkit.node.setSiteVersion(name, v || null));
                        },
                      });
                    }}
                  />
                  {nodePicker.missingHint && <Hint className="text-warning">{nodePicker.missingHint}</Hint>}
                  {nodePicker.lockedHint && <Hint className="text-warning">{nodePicker.lockedHint}</Hint>}
                  {nodePicker.value && <Hint>{t('siteDetail.nodeVersionHint')}</Hint>}
                </div>
              )}

              <dl className="mt-4 divide-y divide-border/60 border-t border-border/60 pt-3">
                <FactRow label={t('siteDetail.fieldUrl')} onCopy={copyUrl} copyLabel={t('sites.copyUrl')}>
                  <Button
                    variant="link"
                    onClick={openUrl}
                    title={detail.url}
                    dir="ltr"
                    className="min-w-0 flex-1 shrink justify-start [&>span]:min-w-0"
                  >
                    <span className="truncate">{detail.url}</span>
                  </Button>
                </FactRow>
                {/* #234: the same site through each web server that also runs on its own ports. */}
                {(detail.extraUrls ?? []).map((x) => (
                  <FactRow
                    key={x.server}
                    label={t('siteDetail.fieldUrlVia', { server: x.label })}
                    copyLabel={t('sites.copyUrl')}
                    onCopy={() =>
                      void runAction({
                        key: `copy-${name}-${x.server}`,
                        successMessage: t('sites.urlCopied'),
                        run: async () => {
                          if (!(await copyText(x.url))) throw new Error(t('sites.copyFailed'));
                        },
                      })
                    }
                  >
                    <Button
                      variant="link"
                      onClick={() => void envkit.shell.openExternal(x.url)}
                      title={x.url}
                      dir="ltr"
                      className="min-w-0 flex-1 shrink justify-start [&>span]:min-w-0"
                    >
                      <span className="truncate">{x.url}</span>
                    </Button>
                  </FactRow>
                ))}
                {!isProxy && (
                  <FactRow
                    label={t('siteDetail.fieldProjectRoot')}
                    value={detail.root}
                    mono
                    openLabel={t(revealFolderLabelKey(envkit.platform))}
                    onOpen={() =>
                      void runAction({
                        key: `explorer-${name}`,
                        label: t(revealFolderLabelKey(envkit.platform)),
                        successToast: false,
                        run: () => envkit.site.openInExplorer(name),
                      })
                    }
                  />
                )}
                {/* Always shown with a way to change it (#202): a folder served from the wrong
                    place answers 403, and the field lives on the Settings tab. Not for a site
                    its dev server answers for (nothing is served from disk then). */}
                {!isProxy && !detail.dev_server?.enabled && (
                  <FactRow label={t('siteDetail.fieldDocumentRoot')}>
                    <span
                      title={detail.doc_root || detail.root}
                      dir="ltr"
                      className="min-w-0 flex-1 truncate font-mono text-xs text-text-secondary rtl:text-end"
                    >
                      {detail.doc_root || detail.root}
                    </span>
                    {!docRootSeen.seen && <NewDot title={t('nav.newFeature')} />}
                    <IconButton
                      size="sm"
                      label={t('siteDetail.changeDocumentRoot')}
                      title={t('siteDetail.changeDocumentRoot')}
                      onClick={() => {
                        docRootSeen.markSeen();
                        void selectTab('config');
                      }}
                      className="opacity-70 group-hover/fact:opacity-100"
                    >
                      <Icon name="edit" size={13} />
                    </IconButton>
                  </FactRow>
                )}
                {detail.envPath && <FactRow label=".env" value={detail.envPath} mono />}
                {detail.laravelLogPath && (
                  <FactRow label={t('siteDetail.fieldLaravelLog')} value={detail.laravelLogPath} mono />
                )}
                {nodeInfo?.nvmrc && (
                  <FactRow label={t('siteDetail.fieldNode')}>
                    <span className="min-w-0 flex-1 truncate text-sm text-foreground">
                      <span className="font-mono">{nodeInfo.nvmrc}</span>{' '}
                      <span className="text-xs text-text-muted">
                        {nodeInfo.resolved.source === 'nvmrc' && nodeInfo.resolved.version
                          ? t('siteDetail.nodeUsedInTerminal', {
                              source: nodeSourceLabel(nodeInfo.resolved.from),
                              version: nodeInfo.resolved.version,
                            })
                          : nodeInfo.resolved.source === 'bundled'
                            ? t('siteDetail.nodeBundled')
                            : nodeInfo.resolved.dir
                              ? nodeInfo.resolved.version
                                ? t('siteDetail.nodeUsedInTerminal', {
                                    source: nodeSourceLabel(nodeInfo.resolved.from),
                                    version: nodeInfo.resolved.version,
                                  })
                                : t('siteDetail.nodeSystem')
                              : t('siteDetail.nodeNotInstalled')}
                      </span>
                    </span>
                  </FactRow>
                )}
              </dl>
            </Panel>

            {/* What this site runs, one row each — click through to its page. */}
            <Panel className="p-2">
              <h2 className="px-3 pb-1 pt-2.5 text-sm font-semibold text-foreground">{t('siteDetail.glance.title')}</h2>
              <ul className="flex flex-col">
                {glanceRows.map((row) => (
                  <li key={row.key}>
                    <button
                      type="button"
                      onClick={() => selectTab(row.tab)}
                      className="group flex w-full items-center gap-3 rounded-lg px-3 py-2.5 text-start transition-colors hover:bg-surface focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60"
                    >
                      <Icon name={row.icon} size={15} className="shrink-0 text-text-muted" aria-hidden />
                      <span className="min-w-0 flex-1 truncate text-sm text-foreground">{row.label}</span>
                      {row.value}
                      <Icon name="chevronRight" size={14} className="shrink-0 text-text-muted transition-transform group-hover:translate-x-0.5 rtl:rotate-180" aria-hidden />
                    </button>
                  </li>
                ))}
              </ul>
            </Panel>
          </div>
        </div>
      )}

      {activeTab === 'scripts' && !isProxy && (
        <>
            {artisanOut !== null && (
              <Section
                title="artisan"
                actions={
                  <IconButton size="sm" label={t('common.dismiss')} onClick={() => setArtisanOut(null)}>
                    <Icon name="dismiss" size={14} />
                  </IconButton>
                }
              >
                <pre className="max-h-72 overflow-auto rounded-lg border border-border bg-background/60 p-3 font-mono text-xs text-text-secondary">
                  {artisanOut}
                </pre>
              </Section>
            )}
          <ScriptsSection key={linkOutput} name={name} initialOutput={linkOutput} />
        </>
      )}

      {activeTab === 'run' && (
        <>
          {isNode && !refused && <DevServerSection name={name} detail={detail} onSaved={load} />}
          {isProxy && <ProxySection name={name} detail={detail} onSaved={load} />}
          {isProxy && <ProxyRoutesSection name={name} detail={detail} onSaved={load} />}
          {laravelTools && <LaravelDevSection name={name} detail={detail} onSaved={load} />}
          {isLaravel && <WorkersSection name={name} detail={detail} onSaved={load} />}
          {!isProxy && <ProcessesSection name={name} detail={detail} onSaved={load} />}
          {!isProxy && <CommandEnvSection key={name} name={name} php={!isNode} onApplied={load} />}
          {!isNode && !isProxy && <LiveReloadSection name={name} detail={detail} onSaved={load} />}
          {!isNode && !isProxy && <XdebugBreakpointsSection detail={detail} onSaved={load} />}
          {workerModeOffered(detail) && (
            <FrankenphpWorkerSection name={name} detail={detail} isLaravel={isLaravel} onSaved={load} />
          )}
          {laravelTools && <OctaneSection name={name} detail={detail} onSaved={load} />}
          {laravelTools && <ReverbSection name={name} detail={detail} onSaved={load} />}
        </>
      )}

      {activeTab === 'schedule' && !isProxy && <CronJobs site={name} laravel={isLaravel} onOpenScheduler={isLaravel ? () => selectTab('run') : undefined} />}

      {activeTab === 'logs' && <OverviewLogs name={name} detail={detail ?? undefined} onSaved={load} />}
      {extraSections.map((s) => activeTab === s.id && <Part key={s.id} of={s.Page} props={{ name, framework: detail.framework }} />)}

      {activeTab === 'backups' && !isProxy && <BackupsSection name={name} />}

      {activeTab === 'secrets' && envkit.secrets && <SecretsPanel project={name} />}

      {activeTab === 'config' && (
        <div className="flex flex-col gap-5">
          <SiteNotesSection name={name} notes={detail.notes} onSaved={load} />
          <Section title={t('siteDetail.configuration')}>
            <div className="flex flex-col gap-3">
              <Toggle
                label={t('siteDetail.enabledToggle', { server: webServerLabel(coerceWebServer(config?.general?.web_server)) })}
                checked={detail.enabled !== false}
                onChange={setSiteEnabled}
              />

              <form
                onSubmit={submitDomain}
                onChange={(e) => {
                  const form = new FormData(e.currentTarget);
                  const text = (box: string) => String(form.get(box) ?? '').trim();
                  setDomainText(JSON.stringify([text('domain'), text('aliases')]));
                }}
                className="mt-2 flex flex-col gap-3"
              >
                <Field label={t('siteDetail.primaryDomain')}>
                  <Input
                    name="domain"
                    defaultValue={detail.hostname}
                    placeholder={detail.defaultHostname}
                    autoComplete="off"
                  />
                </Field>
                <Field label={t('siteDetail.aliasesLabel')}>
                  <Input
                    name="aliases"
                    defaultValue={(detail.aliases ?? []).join(', ')}
                    placeholder="www.example.test, *.example.localhost"
                    autoComplete="off"
                  />
                  <Hint className="mt-1.5 text-xs">{t('siteDetail.aliasesWildcardHint', { tld: config?.general?.tld || 'test' })}</Hint>
                </Field>
                {domainError && <FieldError>{domainError}</FieldError>}
                {(detail.reservedNames?.length ?? 0) > 0 && (
                  <Hint className="text-xs">{t('siteDetail.reservedDomainSaved', { names: (detail.reservedNames ?? []).join(', ') })}</Hint>
                )}
                <div>
                  <Button type="submit" variant="primary" size="sm">
                    {t('siteDetail.saveDomain')}
                  </Button>
                </div>
                <p className="text-xs text-text-muted">{t('siteDetail.saveDomainHint')}</p>
              </form>
              <PublicDomainSwitch
                name={name}
                names={detail.publicNames ?? publicSiteNames(detail.hostname, detail.aliases ?? [], config?.general?.tld || 'test')}
                on={detail.publicHosts === true}
                onSaved={async () => {
                  await refresh();
                  await load();
                }}
              />
              <PublicDomainConfirmModal
                open={pendingDomain !== null}
                names={pendingDomain?.names ?? []}
                onClose={() => setPendingDomain(null)}
                onConfirm={() => {
                  if (pendingDomain) saveDomain(pendingDomain.domain, pendingDomain.aliases, true);
                }}
              />

              {/* Production: dev/prod serving (Node) + real domain HTTPS / Let's Encrypt. */}
              {isNode && <ServingSection name={name} detail={detail} onSaved={load} />}
              <SslSection name={name} detail={detail} onSaved={load} />

              {/* Project folder (#170): where the dev server, terminal and the
                  file manager run. The document root below only changes what the
                  web server serves inside it. */}
              {!isProxy && (
                <div className="mt-2 flex flex-col gap-2 border-t border-border pt-3">
                  <Field label={t('siteDetail.projectFolderLabel')}>
                    <Input value={detail.root} readOnly dir="ltr" className="font-mono" />
                  </Field>
                  <div>
                    <Button
                      size="sm"
                      onClick={changeFolder}
                    >
                      {t('siteDetail.changeProjectFolder')}
                    </Button>
                  </div>
                  <p className="text-xs text-text-muted">{t('siteDetail.projectFolderHint')}</p>
                </div>
              )}

              <div className="mt-2 flex flex-col gap-2 border-t border-border pt-3">
                <Field label={t('siteDetail.documentRootLabel')}>
                  <Input
                    value={docRoot}
                    onChange={(e) => setDocRoot(e.target.value)}
                    dir="ltr"
                    placeholder={detail.doc_root_custom !== undefined && detail.doc_root ? detail.doc_root : 'public'}
                    autoComplete="off"
                  />
                </Field>
                <div>
                  <Button
                    busy={isBusy(`site-docroot-${name}`)}
                    variant="primary"
                    size="sm"
                    onClick={() =>
                      runAction({
                        key: `site-docroot-${name}`,
                        label: t('siteDetail.saveDocumentRoot'),
                        successMessage: t('siteDetail.documentRootSaved'),
                        run: async () => {
                          await envkit.sitesActions.setDocRoot(name, docRoot.trim() || null);
                          docRootStored();
                          docRootKept();
                          await refresh();
                          await load();
                        },
                      })
                    }
                  >
                    {t('siteDetail.saveDocumentRoot')}
                  </Button>
                </div>
                <p className="text-xs text-text-muted">
                  <Trans
                    i18nKey="siteDetail.documentRootHint"
                    components={{ code: <code />, mono: <span className="font-mono" /> }}
                  />
                </p>
              </div>

              {/* Framework override — auto-detection mis-flags some projects
                  (e.g. a PHP project with a package.json reads as Node). Let the
                  user pin the correct type so it's served right. */}
              <div className="mt-2 flex flex-col gap-2 border-t border-border pt-3">
                <Field label={t('siteDetail.frameworkLabel')}>
                  <Dropdown
                    className="max-w-xs"
                    ariaLabel={t('siteDetail.frameworkLabel')}
                    value={detail.framework}
                    options={siteFrameworkOptions(detail.framework, t)}
                    onChange={(v) =>
                      runAction({
                        key: `site-framework-${name}`,
                        label: t('siteDetail.setFramework'),
                        successMessage: t('siteDetail.frameworkUpdated'),
                        run: async () => {
                          await envkit.sitesActions.setFramework(name, v as SiteFramework);
                          await refresh();
                          await load();
                        },
                      })
                    }
                  />
                </Field>
                <p className="text-xs text-text-muted">{t('siteDetail.frameworkHint')}</p>
              </div>

              {/* Node sites are reverse-proxied to a dev server, not served by
                  PHP-FPM, so per-site PHP isolation doesn't apply. */}
              {!isNode && !isLaravelRust && (
                <div className="mt-2 flex flex-col gap-2 border-t border-border pt-3">
                  <Field label={t('siteDetail.phpVersionLabel')}>
                    <Dropdown
                      className="max-w-xs"
                      ariaLabel={t('siteDetail.phpVersionAria')}
                      value={detail.php_version ?? ''}
                      options={sitePhpOptions(detail, phpVersions, t)}
                      onChange={(v) =>
                        runAction({
                          key: `site-php-${name}`,
                          label: t('siteDetail.setPhpVersion'),
                          successMessage: t('siteDetail.phpVersionUpdated'),
                          run: async () => {
                            await envkit.sitesActions.setPhpVersion(name, v || null);
                            await refresh();
                            await load();
                          },
                        })
                      }
                    />
                  </Field>
                  {phpMissingHint}
                  <p className="text-xs text-text-muted">
                    {t('siteDetail.phpIsolateHint')}
                  </p>
                </div>
              )}

            </div>
          </Section>

          <LanPortSection name={name} detail={detail} onSaved={load} />

          {/* The project's committed envkit.json vs this site's setup. */}
          {!isProxy && (
            <ProjectConfigSection
              name={name}
              onApplied={async () => {
                await refresh();
                await load();
              }}
            />
          )}

          <Section title={t('siteDetail.dangerZone')} className="border-danger/30">
            <p className="mb-3 text-sm text-text-muted">{t('siteDetail.dangerZoneHint')}</p>
            <Button variant="danger" size="sm" onClick={() => setRemoveOpen(true)}>
              {t('siteDetail.removeFromEnvKit')}
            </Button>
          </Section>
        </div>
      )}

      {activeTab === 'tinker' && isLaravel && (
        <div className="contents">
          <TinkerSection name={name} detail={detail} />
        </div>
      )}

      {activeTab === 'env' && !isNode && (
        <div className="contents">
          {detail.stack?.id === 'codeigniter' && detail.stack.version !== '3' && (
            <CodeIgniterSection
              name={name}
              hostname={detail.hostname}
              onPrepared={() => setEnvReload((n) => n + 1)}
            />
          )}
          {detail.stack?.id === 'bedrock' && (
            <BedrockSection
              name={name}
              hostname={detail.hostname}
              onPrepared={() => setEnvReload((n) => n + 1)}
            />
          )}
          {isLaravel && <LaravelPrepareSection name={name} onPrepared={() => setEnvReload((n) => n + 1)} />}
          <Section title={t('siteDetail.env.title')}>
            <EnvSection key={envReload} name={name} />
          </Section>
        </div>
      )}

      {activeTab === 'debug' && !isNode && (
        <div className="contents">
          <DebugSection name={name} />
        </div>
      )}

      {activeTab === 'ai' && !isProxy && (
        <>
          {isLaravel && <BoostGuidelineCard name={name} />}
          <SiteAiSection name={name} framework={detail.framework} phpVersion={detail.php_version} />
        </>
      )}

      {activeTab === 'rewrites' && (
        <div className="contents">
          <NginxRewriteSection name={name} detail={detail} onSaved={load} />
          <ProxyRoutesSection name={name} detail={detail} onSaved={load} />
        </div>
      )}

      {activeTab === 'git' && (
        <div className="contents">
          <GitSection name={name} hostname={detail.hostname} />
        </div>
      )}
          </div>
        </div>
      </div>
    </div>
  );
}

type OctaneServerId = 'frankenphp' | 'swoole' | 'roadrunner';
const OCTANE_SERVER_IDS: OctaneServerId[] = ['frankenphp', 'swoole', 'roadrunner'];

/** Laravel Octane: install, enable + server + port, status, restart/stop. The vhost proxies the site's host to it. */
function OctaneSection({
  name,
  detail,
  onSaved,
}: {
  name: string;
  detail: SiteDetailData;
  onSaved: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState('');
  const [port, setPort, portStored] = useSavedDraft(detail.octane?.port != null ? String(detail.octane.port) : '');
  const [server, setServer, serverStored] = useSavedDraft<OctaneServerId | ''>(detail.octane?.server ?? '');
  const [installServer, setInstallServer] = useState<OctaneServerId>(detail.frankenphpInstalled ? 'frankenphp' : 'roadrunner');

  const installed = Boolean(detail.hasOctane);
  const enabled = Boolean(detail.octane?.enabled);
  const state = detail.octaneStatus?.state ?? 'stopped';
  const running = state === 'running';
  const effectiveServer = server || detail.octaneServer || 'frankenphp';

  const run = async (fn: () => Promise<void>, successKey?: string) => {
    setBusy(true);
    try {
      await fn();
      await onSaved();
      if (successKey) toast.success(t(successKey));
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };

  const install = async () => {
    setBusy(true);
    setProgress(t('siteDetail.octane.installing'));
    const off = envkit.site.onOctaneProgress((m) => setProgress(m));
    try {
      await envkit.site.installOctane(name, installServer);
      toast.success(t('siteDetail.octane.installed'));
      await onSaved();
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      off();
      setProgress('');
      setBusy(false);
    }
  };

  const save = (patch: { enabled?: boolean; port?: number | null; server?: OctaneServerId | null }) =>
    run(async () => {
      await envkit.sitesActions.setOctane(name, patch);
      portStored();
      serverStored();
    });

  // octane:start needs PHP's pcntl extension, which Windows PHP doesn't have — the
  // engine refuses it there; keep the toggle only so an old setting can be turned off.
  const windowsBlocked = envkit.platform === 'win32';
  if (windowsBlocked && !enabled) {
    return (
      <Section title={t('siteDetail.octane.title')}>
        <p className="text-sm text-text-secondary">{t('siteDetail.octane.windowsUnsupported')}</p>
      </Section>
    );
  }

  if (!installed) {
    return (
      <Section title={t('siteDetail.octane.title')}>
        <p className="text-sm text-text-secondary">{t('siteDetail.octane.notInstalled')}</p>
        <div className="mt-3 flex flex-wrap items-end gap-3">
          <Field label={t('siteDetail.octane.server')}>
            <Dropdown<OctaneServerId>
              controlSize="sm"
              value={installServer}
              onChange={setInstallServer}
              className="w-48"
              options={OCTANE_SERVER_IDS.map((id) => ({ value: id, label: t(`siteDetail.octane.servers.${id}`) }))}
            />
          </Field>
          <Button variant="primary" size="sm" busy={busy} disabled={busy} onClick={install}>
            {t('siteDetail.octane.install')}
          </Button>
        </div>
        {progress && <p className="mt-2 text-xs text-text-muted">{progress}</p>}
      </Section>
    );
  }

  return (
    <Section
      title={
        <span className="flex items-center gap-2">
          {t('siteDetail.octane.title')}
          <StatusPill state={running ? 'running' : enabled ? 'stopped' : 'muted'}>
            {running ? t('siteDetail.octane.running') : enabled ? t('siteDetail.octane.stopped') : t('siteDetail.octane.disabled')}
          </StatusPill>
        </span>
      }
    >
      <p className="text-sm text-text-secondary">{t('siteDetail.octane.hint', { hostname: detail.hostname })}</p>
      {windowsBlocked && <p className="mt-2 text-sm text-warning">{t('siteDetail.octane.windowsUnsupported')}</p>}
      <div className="mt-4 flex flex-col gap-3">
        <Toggle
          label={t('siteDetail.octane.enable')}
          checked={enabled}
          disabled={busy}
          onChange={(c) => void save({ enabled: c, port: Number(port) || null, server: server || null })}
        />
        <div className="flex flex-wrap items-end gap-3">
          <Field label={t('siteDetail.octane.server')}>
            <Dropdown<OctaneServerId | ''>
              controlSize="sm"
              value={server}
              onChange={setServer}
              className="w-56"
              options={[
                { value: '', label: t('siteDetail.octane.serverAuto', { server: t(`siteDetail.octane.servers.${detail.octaneServer ?? 'frankenphp'}`) }) },
                ...OCTANE_SERVER_IDS.map((id) => ({ value: id, label: t(`siteDetail.octane.servers.${id}`) })),
              ]}
            />
          </Field>
          <Field label={t('siteDetail.octane.port')}>
            <Input controlSize="sm" className="max-w-28" value={port} onChange={(e) => setPort(e.target.value)} inputMode="numeric" placeholder={t('siteDetail.octane.portAuto')} />
          </Field>
          <Button size="sm" variant="primary" disabled={busy} onClick={() => void save({ enabled: true, port: Number(port) || null, server: server || null })}>
            {t('siteDetail.octane.saveAndStart')}
          </Button>
        </div>
        {effectiveServer === 'frankenphp' && !detail.frankenphpInstalled && (
          <p className="text-xs text-warning">{t('siteDetail.octane.frankenphpHint')}</p>
        )}
        {state === 'error' && (
          <Callout tone="danger">{t('siteDetail.octane.failed')}</Callout>
        )}
        <ActionBar
          label={t('siteDetail.octane.title')}
          items={[
            {
              id: 'restart',
              label: t('siteDetail.octane.restart'),
              icon: 'refresh',
              priority: 2,
              disabled: busy || !enabled,
              onSelect: () => run(() => envkit.site.restartOctane(name).then(() => undefined), 'siteDetail.octane.restarted'),
            },
            ...(running
              ? [
                  {
                    id: 'stop',
                    label: t('siteDetail.octane.stop'),
                    icon: 'stop' as const,
                    priority: 1,
                    disabled: busy,
                    onSelect: () => run(() => envkit.site.stopOctane(name).then(() => undefined)),
                  },
                ]
              : []),
            {
              id: 'output',
              label: t('siteDetail.octane.viewOutput'),
              icon: 'log',
              onSelect: () =>
                void openOctaneLog(name).then((ok) => {
                  if (!ok) toast.info(t('siteDetail.octane.noOutput'));
                }),
            },
          ]}
        />
      </div>
    </Section>
  );
}

/** Laravel Reverb (WebSockets): install, enable + port, status, env, restart. */
function ReverbSection({
  name,
  detail,
  onSaved,
}: {
  name: string;
  detail: SiteDetailData;
  onSaved: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState('');
  const [port, setPort] = useState(String(detail.reverb?.port ?? 8080));

  const installed = Boolean(detail.hasReverb);
  const enabled = Boolean(detail.reverb?.enabled);
  const running = detail.reverbStatus?.state === 'running';

  const install = async () => {
    setBusy(true);
    setProgress(t('siteDetail.reverb.installing'));
    const off = envkit.site.onReverbProgress((m) => setProgress(m));
    try {
      await envkit.site.installReverb(name);
      toast.success(t('siteDetail.reverb.installed'));
      await onSaved();
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      off();
      setProgress('');
      setBusy(false);
    }
  };

  const save = async (patch: { enabled?: boolean; port?: number }) => {
    setBusy(true);
    try {
      await envkit.sitesActions.setReverb(name, patch);
      await onSaved();
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };

  const writeEnv = async () => {
    setBusy(true);
    try {
      const res = (await envkit.site.applyReverbEnv(name)) as { updatedKeys?: string[] };
      toast.success(t('siteDetail.reverb.envWritten', { n: res.updatedKeys?.length ?? 0 }));
      await onSaved();
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };

  const restart = async () => {
    setBusy(true);
    try {
      await envkit.site.restartReverb(name);
      await onSaved();
      toast.success(t('siteDetail.reverb.restarted'));
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };

  if (!installed) {
    return (
      <Section title={t('siteDetail.reverb.title')}>
        <p className="text-sm text-text-secondary">{t('siteDetail.reverb.notInstalled')}</p>
        <Button className="mt-3" variant="primary" size="sm" busy={busy} disabled={busy} onClick={install}>
          {t('siteDetail.reverb.install')}
        </Button>
        {progress && <p className="mt-2 text-xs text-text-muted">{progress}</p>}
      </Section>
    );
  }

  return (
    <Section
      title={
        <span className="flex items-center gap-2">
          {t('siteDetail.reverb.title')}
          <StatusPill state={running ? 'running' : enabled ? 'stopped' : 'muted'}>
            {running ? t('siteDetail.reverb.running') : enabled ? t('siteDetail.reverb.stopped') : t('siteDetail.reverb.disabled')}
          </StatusPill>
        </span>
      }
    >
      <p className="text-sm text-text-secondary">{t('siteDetail.reverb.hint')}</p>

      <div className="mt-4 flex flex-col gap-3">
        <Toggle
          label={t('siteDetail.reverb.enable')}
          checked={enabled}
          disabled={busy}
          onChange={(c) => void save({ enabled: c, port: Number(port) || 8080 })}
        />
        <div className="flex items-center gap-2">
          <label className="text-sm text-text-secondary">{t('siteDetail.reverb.port')}</label>
          <Input
            className="max-w-28"
            value={port}
            onChange={(e) => setPort(e.target.value)}
            onBlur={() => enabled && save({ port: Number(port) || 8080 })}
          />
        </div>
        {!detail.redisEnabled && (
          <p className="text-xs text-warning">{t('siteDetail.reverb.redisHint')}</p>
        )}
        <div className="flex items-center gap-2">
          <Button size="sm" disabled={busy} onClick={writeEnv}>
            {t('siteDetail.reverb.writeEnv')}
          </Button>
          <Button size="sm" disabled={busy || !enabled} onClick={restart}>
            {t('siteDetail.reverb.restart')}
          </Button>
        </div>
        {detail.reverbEnvSuggestionText && (
          <pre className="mt-1 overflow-x-auto rounded-lg border border-border bg-background p-3 font-mono text-xs text-text-secondary">
            {detail.reverbEnvSuggestionText}
          </pre>
        )}
      </div>
    </Section>
  );
}

/** Dev-server controls for Node/React/Next.js sites (proxied through .test HTTPS). */
/** Reverse-proxy sites: the only thing to configure is the local target port. */
function ProxySection({
  name,
  detail,
  onSaved,
}: {
  name: string;
  detail: SiteDetailData;
  onSaved: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const [port, setPort, portStored] = useSavedDraft(String(detail.proxyPort ?? ''));
  const target = `http://127.0.0.1:${detail.proxyPort ?? ''}`;
  const dirty = port.trim() !== String(detail.proxyPort ?? '');
  const stored = useDirtyFlag(dirty, undefined, port);

  const save = () =>
    runAction({
      key: `site-proxy-port-${name}`,
      label: t('siteDetail.proxy.save'),
      successMessage: t('siteDetail.proxy.saved'),
      global: true,
      run: async () => {
        const n = Number(port.trim());
        if (!Number.isInteger(n) || n < 1 || n > 65535) throw new Error(t('sites.proxyPortInvalid'));
        await envkit.sitesActions.setProxyPort(name, n);
        stored();
        portStored();
        await refresh();
        await onSaved();
      },
    });

  return (
    <Section
      title={t('siteDetail.proxy.title')}
      actions={
        <Button
          busy={isBusy(`open-proxy-target-${name}`)}
          size="sm"
          onClick={() =>
            runAction({
              key: `open-proxy-target-${name}`,
              successToast: false,
              run: () => envkit.shell.openExternal(target),
            })
          }
        >
          <Icon name="external" size={13} />
          {t('siteDetail.proxy.openTarget')}
        </Button>
      }
    >
      <p className="text-sm text-text-muted">
        <Trans
          i18nKey="siteDetail.proxy.intro"
          values={{ hostname: detail.hostname, target }}
          components={{ mono: <span className="font-mono" dir="ltr" /> }}
        />
      </p>
      <div className="mt-3 flex flex-wrap items-end gap-3">
        <Field label={t('siteDetail.proxy.port')}>
          <Input
            controlSize="sm"
            className="max-w-40"
            value={port}
            inputMode="numeric"
            onChange={(e) => setPort(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault();
                void save();
              }
            }}
          />
        </Field>
        <Button size="sm" variant="primary" onClick={save} disabled={!dirty}>
          {t('siteDetail.proxy.save')}
        </Button>
      </div>
      <p className="mt-3 text-xs text-text-muted">{t('siteDetail.proxy.hint')}</p>
    </Section>
  );
}

export function DevServerSection({
  name,
  detail,
  onSaved,
}: {
  name: string;
  detail: SiteDetailData;
  onSaved: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  const ds = detail.devServer;
  const enabled = Boolean(ds?.enabled);
  const starting = devServerStarting(name, isBusy);
  const status = devServerState(detail.devServerStatus, starting);
  const [port, setPort, portStored] = useSavedDraft(String(ds?.port ?? ''));
  const [script, setScript, scriptStored] = useSavedDraft(ds?.script ?? '');
  type DevRuntime = 'node' | 'bun' | 'deno';
  const [runtime, setRuntime, runtimeStored] = useSavedDraft<DevRuntime>(ds?.runtime ?? 'node');
  const runner = runtime === 'bun' ? 'bun run --bun' : runtime === 'deno' ? 'deno task' : 'npm run';
  const runInTerminal = () =>
    runAction({
      key: `devserver-terminal-${name}`,
      successToast: false,
      run: () => envkit.site.devTerminal(name),
    });

  // Saves of the form overlap while a start runs, and only the last one's text stays stored: an
  // older one that ends late says nothing about what the form shows by then.
  const lastSave = useRef(0);
  const apply = (patch: { enabled?: boolean; port?: number | null; script?: string; runtime?: DevRuntime }, done?: () => void) => {
    // A save that leaves the switch alone starts the server again when it is on, and during a
    // start it is, also while the page still holds the site from before that start.
    const key = freeDevSaveKey(name, patch.enabled ?? starting, isBusy);
    if (!key) return undefined;
    return runAction({
      key,
      label: t('siteDetail.saveDevServer'),
      global: true,
      run: async () => {
        const mine = done ? ++lastSave.current : 0;
        await envkit.sitesActions.setDevServer(name, patch);
        if (mine === lastSave.current) done?.();
        await refresh();
        await onSaved();
      },
    });
  };

  const dirty =
    port.trim() !== String(ds?.port ?? '') || script.trim() !== (ds?.script ?? '') || runtime !== (ds?.runtime ?? 'node');
  const kept = useDirtyFlag(dirty, undefined, JSON.stringify([port, script, runtime]));
  const stored = () => {
    kept();
    portStored();
    scriptStored();
    runtimeStored();
  };
  const save = (on: true | undefined = enabled || undefined) => {
    // Empty is "pick one for me"; anything else that is no port is a typo, not that.
    if (port.trim() && !portBoxValid(port, 1024)) {
      toast.error(t('siteDetail.ds.portInvalid'), { reported: false });
      return;
    }
    void apply({ enabled: on, port: port.trim() ? Number(port.trim()) : null, script: script.trim(), runtime }, stored);
  };
  // Its own command line runs until a script or another runtime is chosen.
  const ownCommand = ds?.command;
  const command = ownCommand && !script.trim() && runtime === 'node' ? ownCommand : `${runner} ${script.trim() || 'dev'}`;
  const devAction = (key: 'restart' | 'stop', label: string, run: () => Promise<unknown>) =>
    runAction({ key: key === 'restart' ? devRestartKey(name) : `devserver-stop-${name}`, label, successToast: false, run: async () => { await run(); await onSaved(); } });

  return (
    <Panel flush className="@container">
      {/* Header: what it is, live state, and whether it starts with the site. */}
      <div className="flex flex-wrap items-center gap-3 p-4">
        <NodeTile id={runtime === 'node' ? 'nodejs' : runtime} size={40}>
          <ServiceLogo id={runtime === 'node' ? 'nodejs' : runtime} size={22} />
        </NodeTile>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="text-base font-semibold text-foreground">{t('siteDetail.ds.title')}</h2>
            <StatusPill state={devServerTone(status)}>
              {t(`siteDetail.state.${status}`)}
              {detail.devServerStatus?.pid ? ` · ${detail.devServerStatus.pid}` : ''}
            </StatusPill>
          </div>
          <p className="mt-0.5 truncate text-xs text-text-muted">
            {t('siteDetail.ds.subtitle', { url: detail.url })}
          </p>
        </div>
        <Toggle label={t('siteDetail.ds.runWithSite')} checked={enabled} onChange={(checked) => apply({ enabled: checked })} />
      </div>

      {/* One row of actions; the primary one follows the state. */}
      <div className="flex flex-wrap items-center gap-2 border-t border-border/60 bg-background/20 px-4 py-3">
        {status === 'running' ? (
          <>
            <Button size="sm" onClick={() => void devAction('restart', t('siteDetail.restartDevServer'), () => envkit.site.restartDevServer(name))}>
              <Icon name="refresh" size={13} />
              {t('siteDetail.restart')}
            </Button>
            <Button size="sm" variant="danger" onClick={() => void devAction('stop', t('siteDetail.stopDevServer'), () => envkit.site.stopDevServer(name))}>
              <Icon name="stop" size={13} />
              {t('siteDetail.stop')}
            </Button>
          </>
        ) : (
          <Button
            size="sm"
            variant="primary"
            busy={starting}
            onClick={() =>
              enabled
                ? void devAction('restart', t('siteDetail.restartDevServer'), () => envkit.site.restartDevServer(name))
                : save(true)
            }
          >
            <Icon name="play" size={13} />
            {t('siteDetail.ds.start')}
          </Button>
        )}
        {status === 'starting' && (
          <Button size="sm" variant="danger" busy={isBusy(`devserver-stop-${name}`)} onClick={() => void devAction('stop', t('siteDetail.stopDevServer'), () => envkit.site.stopDevServer(name))}>
            <Icon name="stop" size={13} />
            {t('siteDetail.stop')}
          </Button>
        )}
        <Button
          busy={isBusy(`devserver-output-${name}`)}
          size="sm"
          variant="ghost"
          onClick={() =>
            runAction({
              key: `devserver-output-${name}`,
              successToast: false,
              run: async () => {
                const ok = await openDevServerLog(name);
                if (!ok) toast.info(t('siteDetail.devOutputEmpty'));
              },
            })
          }
        >
          <Icon name="log" size={13} />
          {t('siteDetail.viewOutput')}
        </Button>
        <Button size="sm" variant="ghost" onClick={runInTerminal} title={t('siteDetail.runInTerminalHint')}>
          <Icon name="terminal" size={13} />
          {t('siteDetail.runInTerminal')}
        </Button>
        <code className="ms-auto hidden truncate rounded-md bg-background/60 px-2 py-1 font-mono text-2xs text-text-secondary ring-1 ring-inset ring-border sm:block" title={command}>
          <bdi dir="ltr">{command}</bdi>
        </code>
      </div>

      <DevServerFailure status={detail.devServerStatus} state={status} />

      {/* Settings: port, script, runtime. Save appears only when something changed. */}
      <div className="grid gap-3 border-t border-border/60 p-4 @xl:grid-cols-[8rem_10rem_minmax(0,1fr)]">
        <Field label={t('siteDetail.ds.port')}>
          <Input controlSize="sm" value={port} onChange={(e) => setPort(e.target.value)} placeholder="auto" autoComplete="off" inputMode="numeric" />
        </Field>
        <Field label={t('siteDetail.ds.script')}>
          <Input controlSize="sm" value={script} onChange={(e) => setScript(e.target.value)} placeholder={ownCommand && runtime === 'node' ? ownCommand : 'dev'} autoComplete="off" className="font-mono" />
        </Field>
        <Field label={t('siteDetail.devRuntimeLabel')}>
          <SegmentedControl
            aria-label={t('siteDetail.devRuntimeLabel')}
            value={runtime}
            onChange={setRuntime}
            options={(['node', 'bun', 'deno'] as const).map((rt) => ({
              value: rt,
              label: (
                <>
                  <ServiceLogo id={rt === 'node' ? 'nodejs' : rt} size={14} />
                  {rt === 'node' ? 'Node.js' : rt === 'bun' ? 'Bun' : 'Deno'}
                </>
              ),
            }))}
          />
        </Field>
        <p className="text-xs text-text-muted @xl:col-span-3">
          {ownCommand ? (
            <Trans
              i18nKey="siteDetail.ds.ownCommandHint"
              values={{ command: ownCommand }}
              components={{ mono: <span className="break-all font-mono" dir="ltr" /> }}
            />
          ) : (
            t('siteDetail.ds.portHint')
          )}
        </p>
        {dirty && (
          <div className="flex items-center gap-2 @xl:col-span-3">
            <Button size="sm" variant="primary" busy={freeDevSaveKey(name, enabled || starting, isBusy) === null} onClick={() => save()}>
              {enabled ? t('siteDetail.ds.saveRestart') : t('siteDetail.ds.save')}
            </Button>
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                setPort(String(ds?.port ?? ''));
                setScript(ds?.script ?? '');
                setRuntime(ds?.runtime ?? 'node');
              }}
            >
              {t('common.cancel')}
            </Button>
          </div>
        )}
      </div>
    </Panel>
  );
}

const REWRITE_TEMPLATES: { value: NonNullable<SiteDetailData['rewrite']>; labelKey: string }[] = [
  { value: 'laravel', labelKey: 'siteDetail.tplLaravel' },
  { value: 'wordpress', labelKey: 'siteDetail.tplWordpress' },
  { value: 'spa', labelKey: 'siteDetail.tplSpa' },
  { value: 'static', labelKey: 'siteDetail.tplStatic' },
  { value: 'thinkphp', labelKey: 'siteDetail.tplThinkphp' },
  { value: 'phpbb', labelKey: 'siteDetail.tplPhpbb' },
];

/** Per-site URL rewriting: template + raw nginx directives + open the config. */
function NginxRewriteSection({
  name,
  detail,
  onSaved,
}: {
  name: string;
  detail: SiteDetailData;
  onSaved: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { config, refresh } = useStore();
  const webServer = coerceWebServer(config?.general?.web_server);
  const isApache = webServer === 'apache';
  const isCaddy = isCaddyFamily(webServer);
  // Node sites are reverse-proxied to their dev server, so the file-mapping
  // rewrite template is ignored — only the extra nginx directives still apply.
  const isNode = Boolean(detail.isNode);
  const defaultTpl = detail.framework === 'wordpress' ? 'wordpress' : 'laravel';
  const [tpl, setTpl, tplStored] = useSavedDraft<NonNullable<SiteDetailData['rewrite']>>(detail.rewrite ?? defaultTpl);
  const [extra, setExtra, extraStored] = useSavedDraft(detail.nginx_extra ?? '');
  const custom = detail.custom_config === true;
  const { confirm, dialog: confirmDialog } = useConfirm();
  const forceHttps: 'default' | 'on' | 'off' =
    detail.force_https === true ? 'on' : detail.force_https === false ? 'off' : 'default';

  const stored = useDirtyFlag(tpl !== (detail.rewrite ?? defaultTpl) || extra.trim() !== (detail.nginx_extra ?? '').trim(), undefined, JSON.stringify([tpl, extra]));

  return (
    <Section title={t('siteDetail.rewriteTitle')}>
      {confirmDialog}
      {isApache ? (
        <p className="text-sm text-text-muted">
          {t('siteDetail.rewriteApacheNote')}
        </p>
      ) : isCaddy ? (
        <p className="text-sm text-text-muted">
          {t(webServer === 'frankenphp' ? 'siteDetail.rewriteFrankenphpNote' : 'siteDetail.rewriteCaddyNote')}
        </p>
      ) : (
        <p className="text-sm text-text-muted">
          {t('siteDetail.rewriteIntro')}
        </p>
      )}

      {isNode && (
        <p className="mt-3 rounded-md border border-border bg-background/60 px-3 py-2 text-xs text-text-muted">
          {t('siteDetail.rewriteNodeNote')}
        </p>
      )}

      <div className="mt-3 rounded-lg border border-border/60 px-3 py-2">
        <Toggle
          label={t('siteDetail.customConfigLabel')}
          checked={custom}
          onChange={async (v) => {
            // Turning it off hands the vhost back to EnvKit (an edited file is kept as .disabled): ask first.
            if (!v) {
              const ok = await confirm({
                title: t('siteDetail.customConfigOffTitle'),
                message: t('siteDetail.customConfigOffBody'),
                confirmLabel: t('siteDetail.customConfigOffConfirm'),
              });
              if (!ok) return;
            }
            await runAction({
              key: `site-customcfg-${name}`,
              label: t('siteDetail.customConfigLabel'),
              global: true,
              run: async () => {
                await envkit.sitesActions.setCustomConfig(name, v);
                await refresh();
                await onSaved();
              },
            });
          }}
        />
        <p className="mt-1 text-xs text-text-muted">{t('siteDetail.customConfigHint')}</p>
      </div>

      <div className="mt-3">
        <Field label={t('siteDetail.forceHttpsLabel')}>
          <Dropdown
            className="max-w-md"
            ariaLabel={t('siteDetail.forceHttpsLabel')}
            value={forceHttps}
            disabled={custom}
            options={[
              {
                value: 'default',
                label: t('siteDetail.forceHttpsDefault', {
                  state: config?.general?.force_https === true ? t('siteDetail.forceHttpsOnWord') : t('siteDetail.forceHttpsOffWord'),
                }),
              },
              { value: 'on', label: t('siteDetail.forceHttpsOn') },
              { value: 'off', label: t('siteDetail.forceHttpsOff') },
            ]}
            onChange={(v) =>
              runAction({
                key: `site-forcehttps-${name}`,
                label: t('siteDetail.forceHttpsLabel'),
                global: true,
                run: async () => {
                  await envkit.sitesActions.setRewrite(name, { force_https: v === 'default' ? null : v === 'on' });
                  await refresh();
                  await onSaved();
                },
              })
            }
          />
        </Field>
        <p className="mt-1 text-xs text-text-muted">{t('siteDetail.forceHttpsHint')}</p>
      </div>

      <div className="mt-3 flex flex-col gap-3">
        {!isNode && (
          <Field label={t('siteDetail.rewriteTemplateLabel')}>
            <Dropdown
              className="max-w-md"
              ariaLabel={t('siteDetail.rewriteTemplateAria')}
              value={tpl}
              disabled={isApache || custom}
              options={REWRITE_TEMPLATES.map((tplItem) => ({ value: tplItem.value, label: t(tplItem.labelKey) }))}
              onChange={(v) => setTpl(v)}
            />
          </Field>
        )}

        <Field label={t('siteDetail.extraDirectivesLabel')}>
          <Textarea dir="ltr"
            value={extra}
            disabled={isApache || isCaddy || custom}
            onChange={(e) => setExtra(e.target.value)}
            rows={5}
            spellCheck={false}
            placeholder={'location /health {\n  default_type text/plain;\n  return 200 "ok";\n}'}
            className="font-mono text-xs"
          />
        </Field>
        <p className="text-xs text-text-muted">
          <Trans i18nKey="siteDetail.extraDirectivesHint" components={{ code: <code />, mono: <span className="font-mono" /> }} />
        </p>

        <div className="flex items-center gap-2">
          <Button
            busy={isBusy(`site-rewrite-${name}`)}
            variant="primary"
            size="sm"
            disabled={isApache || custom}
            onClick={() =>
              runAction({
                key: `site-rewrite-${name}`,
                label: t('siteDetail.saveRewriteRules'),
                successMessage: t('siteDetail.rewriteApplied'),
                global: true,
                run: async () => {
                  await envkit.sitesActions.setRewrite(name, { rewrite: tpl, nginx_extra: extra });
                  stored();
                  tplStored();
                  extraStored();
                  await refresh();
                  await onSaved();
                },
              })
            }
          >
            {t('siteDetail.saveAndApply')}
          </Button>
          <Button
            busy={isBusy(`site-openconf-${name}`)}
            size="sm"
            onClick={() =>
              runAction({
                key: `site-openconf-${name}`,
                label: t('siteDetail.openWebConfig'),
                successToast: false,
                run: async () => {
                  await envkit.sitesActions.openWebConfig(name);
                },
              })
            }
          >
            {t('siteDetail.openConfigFile')}
          </Button>
        </div>
      </div>
    </Section>
  );
}

type QueueWorkerDraft = NonNullable<SiteDetailData['queueWorkers']>[number];

function newQueueWorker(): QueueWorkerDraft {
  return {
    id: crypto.randomUUID().slice(0, 8),
    label: '',
    enabled: true,
    queue: 'default',
    tries: 3,
    timeout: 60,
    sleep: 3,
    memory: 128,
    processes: 1,
  };
}

function workerLabelNames(workers: QueueWorkerDraft[]): string[] {
  return workers.map((w) => w.label);
}

/**
 * Numeric form value → valid optional field. The engine rejects NaN/negative
 * (`normalizeOptionalNumber` throws), so a typed "-5" or stray non-numeric must
 * become "unset" here instead of surfacing as a save error.
 */
function optionalNonNegative(raw: string): number | undefined {
  if (raw.trim() === '') return undefined;
  const n = Number(raw);
  return Number.isFinite(n) && n >= 0 ? n : undefined;
}

function defaultQueueWorkerDraft(): QueueWorkerDraft {
  return {
    id: 'default',
    label: 'default',
    enabled: true,
    queue: 'default',
    tries: 3,
    timeout: 60,
    sleep: 3,
    memory: 128,
    processes: 1,
  };
}

/** Laravel queue workers + scheduler: add/edit/remove workers, toggle scheduler, view logs. */
function WorkersSection({
  name,
  detail,
  onSaved,
}: {
  name: string;
  detail: SiteDetailData;
  onSaved: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [busy, setBusy] = useState(false);
  const [workers, setWorkers] = useState<QueueWorkerDraft[]>(
    (detail.queueWorkers ?? []).filter((w): w is QueueWorkerDraft => Boolean(w?.id && w?.label)),
  );
  const [editingId, setEditingId] = useState<string | null>(null);
  const [draft, setDraft] = useState<QueueWorkerDraft | null>(null);
  const [liveStatus, setLiveStatus] = useState(detail.workersStatus);

  useEffect(() => {
    setWorkers(
      (detail.queueWorkers ?? []).filter((w): w is QueueWorkerDraft => Boolean(w?.id && w?.label)),
    );
  }, [detail.queueWorkers]);

  useEffect(() => {
    setLiveStatus(detail.workersStatus);
  }, [detail.workersStatus]);

  const pollWorkers = useCallback(async () => {
    try {
      setLiveStatus(
        (await envkit.site.workersStatus(name)) as SiteDetailData['workersStatus'],
      );
    } catch {
      // ignore polling errors
    }
  }, [name]);
  useEffect(() => {
    void pollWorkers();
  }, [pollWorkers]);
  useVisibilityPausedInterval(() => void pollWorkers(), 4000);
  // queue:listen per worker (first release after 0.33.0-beta.54).
  const workerModeSeen = useSeenFeature('feat-workers-listen-mode');

  if (!detail.hasArtisan) {
    return (
      <Section>
        <p className="text-sm text-text-secondary">{t('siteDetail.workers.notLaravel')}</p>
      </Section>
    );
  }

  const schedulerEnabled = Boolean(detail.scheduler?.enabled);
  const schedulerRunning = liveStatus?.scheduler?.state === 'running';

  const saveWorkers = async (next: QueueWorkerDraft[]) => {
    setBusy(true);
    try {
      const result = (await envkit.sitesActions.setQueueWorkers(name, next)) as {
        detail?: SiteDetailData;
      };
      const saved = (result.detail?.queueWorkers ?? []).filter((w): w is QueueWorkerDraft =>
        Boolean(w?.id && w?.label),
      );
      setWorkers(saved.length > 0 ? saved : next);
      await onSaved();
      toast.success(t('siteDetail.workers.saved'));
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };

  const toggleScheduler = async (enabled: boolean) => {
    setBusy(true);
    try {
      await envkit.sitesActions.setScheduler(name, { enabled });
      await onSaved();
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };

  const restartScheduler = async () => {
    setBusy(true);
    try {
      await envkit.site.restartScheduler(name);
      await onSaved();
      toast.success(t('siteDetail.workers.schedulerRestarted'));
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };

  const restartWorker = async (workerId: string) => {
    setBusy(true);
    try {
      await envkit.site.restartQueueWorker(name, workerId);
      await onSaved();
      toast.success(t('siteDetail.workers.restarted'));
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };

  const workerStatus = (workerId: string) =>
    liveStatus?.queueWorkers?.find((w) => w.workerId === workerId);

  const openWorkerLog = (workerId: string, label: string) =>
    void openLogById(`queue:${name}:${workerId}`, `${label} log`);

  const openSchedulerLog = () => void openLogById(`scheduler:${name}`, 'Scheduler log');

  const startEdit = (worker: QueueWorkerDraft) => {
    setEditingId(worker.id);
    setDraft({ ...worker });
  };

  const startAdd = () => {
    const w = newQueueWorker();
    w.label = nextQueueWorkerLabel(workerLabelNames(workers));
    setEditingId(w.id);
    setDraft(w);
  };

  const hasDefaultWorker = workers.some(
    (w) => w.label.toLowerCase() === 'default' || w.id === 'default',
  );

    const addDefaultWorker = async () => {
    if (hasDefaultWorker) {
      toast.error(t('siteDetail.workers.defaultWorkerExists'), { reported: false });
      return;
    }
    setBusy(true);
    try {
      const result = (await envkit.sitesActions.setQueueWorkers(name, [
        ...workers,
        defaultQueueWorkerDraft(),
      ])) as { detail?: SiteDetailData };
      const saved = (result.detail?.queueWorkers ?? []).filter((w): w is QueueWorkerDraft =>
        Boolean(w?.id && w?.label),
      );
      setWorkers(saved.length > 0 ? saved : [...workers, defaultQueueWorkerDraft()]);
      await onSaved();
      toast.success(t('siteDetail.workers.saved'));
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };

  const cancelEdit = () => {
    setEditingId(null);
    setDraft(null);
  };

  const commitDraft = async () => {
    if (!draft) return;
    const exists = workers.some((w) => w.id === draft.id);
    const trimmedLabel = draft.label.trim();
    const payload = {
      ...draft,
      label: exists
        ? trimmedLabel || workers.find((w) => w.id === draft.id)?.label || ''
        : trimmedLabel,
      extraArgs: draft.extraArgs?.trim() || undefined,
    };
    const next = exists
      ? workers.map((w) => (w.id === draft.id ? payload : w))
      : [...workers, payload];
    await saveWorkers(next);
    cancelEdit();
  };

  const isNewDraft = Boolean(draft && !workers.some((w) => w.id === draft.id));
  const suggestedWorkerName = nextQueueWorkerLabel(workerLabelNames(workers));

  const removeWorker = async (workerId: string) => {
    await saveWorkers(workers.filter((w) => w.id !== workerId));
    if (editingId === workerId) cancelEdit();
  };

  const toggleWorkerEnabled = async (workerId: string, enabled: boolean) => {
    await saveWorkers(workers.map((w) => (w.id === workerId ? { ...w, enabled } : w)));
  };

  return (
    <div className="flex flex-col gap-4">
      <Section
        title={
          <span className="flex items-center gap-2">
            {t('siteDetail.workers.schedulerTitle')}
            <StatusPill state={schedulerRunning ? 'running' : schedulerEnabled ? 'stopped' : 'muted'}>
              {schedulerRunning
                ? t('siteDetail.workers.running')
                : schedulerEnabled
                  ? t('siteDetail.workers.stopped')
                  : t('siteDetail.glance.off')}
            </StatusPill>
          </span>
        }
      >
        <p className="text-sm text-text-secondary">{t('siteDetail.workers.schedulerHint')}</p>
        <div className="mt-4 flex items-center gap-3">
          <Toggle
            label={t('siteDetail.workers.enableScheduler')}
            checked={schedulerEnabled}
            disabled={busy}
            onChange={(c) => void toggleScheduler(c)}
          />
          <div className="flex shrink-0 items-center gap-2">
            <Button size="sm" disabled={busy || !schedulerEnabled} onClick={() => void restartScheduler()}>
              {t('siteDetail.workers.restart')}
            </Button>
            <Button size="sm" variant="ghost" disabled={busy} onClick={openSchedulerLog}>
              {t('siteDetail.workers.viewLog')}
            </Button>
          </div>
        </div>
      </Section>

      <Section
        title={t('siteDetail.workers.queueWorkersTitle')}
        actions={
          <>
            {/* With no worker yet, the empty state below has this button. */}
            {!hasDefaultWorker && (workers.length > 0 || editingId !== null) && (
              <Button
                size="sm"
                variant="primary"
                disabled={busy || editingId !== null}
                onClick={() => void addDefaultWorker()}
              >
                {t('siteDetail.workers.addDefaultWorker')}
              </Button>
            )}
            <Button size="sm" disabled={busy || editingId !== null} onClick={startAdd}>
              {t('siteDetail.workers.addWorker')}
            </Button>
          </>
        }
      >
        <p className="text-sm text-text-secondary">{t('siteDetail.workers.hint')}</p>

        {workers.length === 0 && editingId === null && (
          <Empty className="mt-4">
            <span className="flex flex-col items-center gap-3">
              {t('siteDetail.workers.noWorkers')}
              <Button
                size="sm"
                variant="primary"
                disabled={busy}
                onClick={() => void addDefaultWorker()}
              >
                {t('siteDetail.workers.addDefaultWorker')}
              </Button>
            </span>
          </Empty>
        )}

        <div className="mt-4 flex flex-col gap-3">
          {workers.map((worker) => {
            if (!worker?.id) return null;
            const st = workerStatus(worker.id);
            const running = st?.state === 'running';
            const workerEnabled = worker.enabled === true;
            return (
              <div
                key={worker.id}
                className="rounded-lg border border-border bg-background/50 p-4"
              >
                <div className="flex items-center justify-between gap-3">
                  <div className="flex min-w-0 items-center gap-2">
                    <span className="truncate font-medium text-foreground">{worker.label}</span>
                    <StatusPill state={running ? 'running' : workerEnabled ? 'stopped' : 'muted'}>
                      {st && workerEnabled
                        ? t('siteDetail.workers.statusRunning', {
                            running: st.running,
                            total: st.total,
                          })
                        : workerEnabled
                          ? t('siteDetail.workers.stopped')
                          : t('siteDetail.workers.disabled')}
                    </StatusPill>
                  </div>
                  <div className="flex min-w-0 flex-1 items-center justify-end gap-3">
                    <div className="shrink-0">
                      <Toggle
                        label={t('siteDetail.workers.enable')}
                        checked={workerEnabled}
                        disabled={busy}
                        onChange={(c) => void toggleWorkerEnabled(worker.id, c)}
                      />
                    </div>
                    <ActionBar
                      align="end"
                      label={worker.label}
                      items={[
                        {
                          id: 'edit',
                          label: t('siteDetail.workers.edit'),
                          icon: 'edit',
                          priority: 3,
                          disabled: busy,
                          onSelect: () => startEdit(worker),
                        },
                        {
                          id: 'restart',
                          label: t('siteDetail.workers.restart'),
                          icon: 'refresh',
                          priority: 2,
                          disabled: busy || !workerEnabled,
                          onSelect: () => void restartWorker(worker.id),
                        },
                        {
                          id: 'log',
                          label: t('siteDetail.workers.viewLog'),
                          icon: 'log',
                          variant: 'ghost',
                          priority: 1,
                          disabled: busy,
                          onSelect: () => openWorkerLog(worker.id, worker.label),
                        },
                        {
                          id: 'remove',
                          label: t('siteDetail.workers.remove'),
                          icon: 'dismiss',
                          variant: 'danger',
                          disabled: busy,
                          onSelect: () => void removeWorker(worker.id),
                        },
                      ]}
                    />
                  </div>
                </div>
                <p className="mt-2 flex flex-wrap items-center gap-x-1 text-xs text-text-muted">
                  {[
                    worker.connection && `connection: ${worker.connection}`,
                    worker.queue && `queue: ${worker.queue}`,
                    worker.processes && worker.processes > 1 && `×${worker.processes}`,
                  ]
                    .filter(Boolean)
                    .join(' · ')}
                  {worker.extraArgs?.trim() ? (
                    <>
                      {(worker.connection || worker.queue || (worker.processes && worker.processes > 1))
                        ? ' · '
                        : null}
                      <span className="font-mono truncate max-w-[20rem]" title={worker.extraArgs}>
                        {worker.extraArgs}
                      </span>
                    </>
                  ) : null}
                </p>
              </div>
            );
          })}
        </div>

        {draft && editingId && (
          <div className="mt-4 rounded-lg border border-border bg-background p-4">
            <div className="grid gap-3 sm:grid-cols-2">
              <Field label={t('siteDetail.workers.label')}>
                <Input
                  placeholder={
                    isNewDraft
                      ? suggestedWorkerName
                      : t('siteDetail.workers.labelPlaceholder')
                  }
                  value={draft.label}
                  onChange={(e) => setDraft({ ...draft, label: e.target.value })}
                />
              </Field>
              <div className="sm:col-span-2">
                <Field label={t('siteDetail.workers.mode')}>
                  <div className="flex items-center gap-2">
                    <Dropdown
                      controlSize="sm"
                      className="w-full max-w-[22rem]"
                      value={draft.mode ?? 'work'}
                      onChange={(v) => {
                        workerModeSeen.markSeen();
                        setDraft({ ...draft, mode: v === 'listen' ? 'listen' : undefined });
                      }}
                      options={[
                        { value: 'work', label: t('siteDetail.workers.modeWork') },
                        { value: 'listen', label: t('siteDetail.workers.modeListen') },
                      ]}
                    />
                    {!workerModeSeen.seen && <NewDot title={t('nav.newFeature')} />}
                  </div>
                </Field>
                <p className="mt-1 text-xs text-text-secondary">{t('siteDetail.workers.modeHint')}</p>
              </div>
              <Field label={t('siteDetail.workers.connection')}>
                <Input
                  placeholder="redis"
                  value={draft.connection ?? ''}
                  onChange={(e) => setDraft({ ...draft, connection: e.target.value })}
                />
              </Field>
              <Field label={t('siteDetail.workers.queue')}>
                <Input
                  value={draft.queue ?? ''}
                  onChange={(e) => setDraft({ ...draft, queue: e.target.value })}
                />
              </Field>
              <Field label={t('siteDetail.workers.processes')}>
                <Input
                  type="number"
                  min={1}
                  max={10}
                  value={String(draft.processes ?? 1)}
                  onChange={(e) =>
                    setDraft({ ...draft, processes: Number(e.target.value) || 1 })
                  }
                />
              </Field>
              <Field label={t('siteDetail.workers.tries')}>
                <Input
                  type="number"
                  min={0}
                  value={String(draft.tries ?? '')}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      tries: optionalNonNegative(e.target.value),
                    })
                  }
                />
              </Field>
              <Field label={t('siteDetail.workers.timeout')}>
                <Input
                  type="number"
                  min={0}
                  value={String(draft.timeout ?? '')}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      timeout: optionalNonNegative(e.target.value),
                    })
                  }
                />
              </Field>
              <Field label={t('siteDetail.workers.sleep')}>
                <Input
                  type="number"
                  min={0}
                  value={String(draft.sleep ?? '')}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      sleep: optionalNonNegative(e.target.value),
                    })
                  }
                />
              </Field>
              <Field label={t('siteDetail.workers.memory')}>
                <Input
                  type="number"
                  min={0}
                  value={String(draft.memory ?? '')}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      memory: optionalNonNegative(e.target.value),
                    })
                  }
                />
              </Field>
              <Field label={t('siteDetail.workers.maxJobs')}>
                <Input
                  type="number"
                  min={0}
                  value={String(draft.maxJobs ?? '')}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      maxJobs: optionalNonNegative(e.target.value),
                    })
                  }
                />
              </Field>
              <div className="sm:col-span-2">
                <Field label={t('siteDetail.workers.extraArgs')}>
                  <Input dir="ltr"
                    className="font-mono"
                    placeholder={t('siteDetail.workers.extraArgsPlaceholder')}
                    value={draft.extraArgs ?? ''}
                    onChange={(e) => setDraft({ ...draft, extraArgs: e.target.value })}
                  />
                </Field>
              </div>
              <div className="flex items-center sm:col-span-2">
                <Toggle
                  label={t('siteDetail.workers.enable')}
                  checked={draft.enabled === true}
                  disabled={busy}
                  onChange={(c) => setDraft({ ...draft, enabled: c })}
                />
              </div>
            </div>
            <div className="mt-4 flex gap-2">
              <Button
                size="sm"
                variant="primary"
                busy={busy}
                disabled={busy}
                onClick={() => void commitDraft()}
              >
                {t('siteDetail.workers.save')}
              </Button>
              <Button size="sm" disabled={busy} onClick={cancelEdit}>
                {t('common.cancel')}
              </Button>
            </div>
          </div>
        )}
      </Section>
    </div>
  );
}

const DEFAULT_TINKER_CODE = 'User::find(1);';
const TINKER_HISTORY_MAX = 20;

function tinkerHistoryKey(name: string): string {
  return `envkit.tinker.history.${name}`;
}
function loadTinkerHistory(name: string): string[] {
  try {
    const raw = localStorage.getItem(tinkerHistoryKey(name));
    const parsed = raw ? JSON.parse(raw) : [];
    return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === 'string') : [];
  } catch {
    return [];
  }
}

/** In-app Laravel Tinker console (one-shot `php artisan tinker --execute`). */
function TinkerSection({ name, detail }: { name: string; detail: SiteDetailData }) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const [code, setCode] = useState(DEFAULT_TINKER_CODE);
  const [output, setOutput] = useState<string | null>(null);
  const [running, setRunning] = useState(false);
  const [history, setHistory] = useState<string[]>(() => loadTinkerHistory(name));
  const skipCodeSaveRef = useRef(true);
  // Ctrl/Cmd+Enter runs from inside the editor; ref keeps the keymap closure fresh.
  const runRef = useRef<() => void>(() => {});

  useEffect(() => {
    const session = loadTinkerSession(name);
    if (session) {
      setCode(session.code);
      setOutput(session.output);
    } else {
      setCode(DEFAULT_TINKER_CODE);
      setOutput(null);
    }
    setHistory(loadTinkerHistory(name));
    skipCodeSaveRef.current = true;
  }, [name]);

  useEffect(() => {
    if (!detail.hasArtisan) return;
    if (skipCodeSaveRef.current) {
      skipCodeSaveRef.current = false;
      return;
    }
    const id = window.setTimeout(() => {
      saveTinkerSession(name, { code });
    }, 400);
    return () => window.clearTimeout(id);
  }, [name, code, detail.hasArtisan]);

  if (!detail.hasArtisan) {
    return (
      <Section>
        <p className="text-sm text-text-secondary">{t('siteDetail.tinkerNoArtisan')}</p>
      </Section>
    );
  }

  const pushHistory = (snippet: string) => {
    const trimmed = snippet.trim();
    if (!trimmed) return;
    setHistory((prev) => {
      const next = [trimmed, ...prev.filter((s) => s !== trimmed)].slice(0, TINKER_HISTORY_MAX);
      try {
        localStorage.setItem(tinkerHistoryKey(name), JSON.stringify(next));
      } catch {
        /* storage full / unavailable — history is best-effort */
      }
      return next;
    });
  };

  const run = () =>
    runAction({
      key: `tinker-eval-${name}`,
      label: t('siteDetail.tinkerRun'),
      successToast: false,
      run: async () => {
        setRunning(true);
        setOutput(t('siteDetail.tinkerRunning'));
        try {
          const text = await envkit.site.tinkerEval(name, code);
          setOutput(text);
          saveTinkerSession(name, { code, output: text });
          pushHistory(code);
        } finally {
          setRunning(false);
        }
      },
    });

  const outputMuted = running || output === t('siteDetail.tinkerRunning');
  const codeEmpty = !code.trim();
  // Keep the editor's Ctrl/Cmd+Enter keymap pointed at the latest run guard.
  runRef.current = () => {
    if (!running && !codeEmpty) void run();
  };

  return (
    <Section
      className="space-y-4"
      title={t('siteDetail.tabTinker')}
      actions={
        <>
          {history.length > 0 && (
            <Dropdown
              controlSize="sm"
              value=""
              ariaLabel={t('siteDetail.tinkerHistory')}
              placeholder={t('siteDetail.tinkerHistory')}
              className="w-44"
              options={history.map((snippet, i) => ({
                value: String(i),
                label: snippet.replace(/\s+/g, ' ').slice(0, 48),
              }))}
              onChange={(v) => {
                const snippet = history[Number(v)];
                if (snippet !== undefined) setCode(snippet);
              }}
            />
          )}
          <Button
            variant="primary"
            size="sm"
            busy={running}
            disabled={running || codeEmpty}
            onClick={() => void run()}
            title={t('siteDetail.tinkerRunShortcut')}
          >
            {t('siteDetail.tinkerRun')}
          </Button>
          <Button
            size="sm"
            disabled={running}
            onClick={() => {
              setCode('');
              setOutput(null);
              clearTinkerSession(name);
            }}
          >
            {t('siteDetail.tinkerClear')}
          </Button>
        </>
      }
    >
      <Hint>{t('siteDetail.tinkerHint')}</Hint>

      <div className="grid min-h-[28rem] grid-cols-1 gap-4 lg:grid-cols-2">
        <div className="flex min-h-0 flex-col">
          <div className="mb-2 flex items-center justify-between gap-2">
            <p className="text-xs font-medium text-text-muted">{t('siteDetail.tinkerCode')}</p>
            <Badge tone="primary">PHP · Laravel</Badge>
          </div>
          <div className="min-h-[24rem] flex-1 overflow-hidden rounded-md border border-input bg-background/60">
            <Suspense fallback={<div className="min-h-[24rem]" />}>
              <TinkerEditor value={code} onChange={setCode} onRun={() => runRef.current()} />
            </Suspense>
          </div>
        </div>

        <div className="flex min-h-0 flex-col">
          <p className="mb-2 text-xs font-medium text-text-muted">{t('siteDetail.tinkerOutput')}</p>
          <div className="min-h-[24rem] flex-1 overflow-auto rounded-lg border border-border bg-background/60 p-3">
            <TinkerOutput
              text={output}
              placeholder={t('siteDetail.tinkerEmpty')}
              muted={outputMuted}
            />
          </div>
        </div>
      </div>
    </Section>
  );
}
