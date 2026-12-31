import { Fragment, memo, useCallback, useEffect, useId, useMemo, useRef, useState, type ReactNode } from 'react';
import { PasswordInput } from '@/components/ui/PasswordInput';
import type { TFunction } from 'i18next';
import { useTranslation } from 'react-i18next';
import { Link, useLocation, useNavigate } from 'react-router-dom';
import { Badge, Button, Empty, Field, FieldError, Hint, IconButton, Input, NewDot, PANEL_CLASS, SearchInput, Spinner, Toggle, StatusPill } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { Anim } from '@/components/ui/Anim';
import { FilterMenu, FilterSummary, type FilterSection } from '@/components/ui/FilterMenu';
import { ActionBar } from '@/components/ui/ActionBar';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import { SiteGroupModal } from '@/components/SiteGroupModal';
import { RemoveSiteModal } from '@/components/RemoveSiteModal';
import { CloneSiteModal } from '@/components/CloneSiteModal';
import { Modal } from '@/components/ui/Modal';
import { ConfirmModal } from '@/components/ConfirmModal';
import { FrameworkLogo } from '@/components/FrameworkLogo';
import { NewProjectPicker, type NewProjectChoice } from '@/components/NewProjectPicker';
import { SiteIcon } from '@/components/SiteIcon';
import { SiteAsleepControls, SiteAwakeUntil, SiteUsagePill } from '@/components/SiteUsagePill';
import { SLEEP_MENU_FEATURE_ID, useSleepMenuItems } from '@/components/site-sleep-menu';
import { SiteDevControl, useShowDevOutput } from '@/components/SiteDevControl';
import { SiteRefusedControls } from '@/components/SiteRefused';
import { PARKED_START_FEATURE, SiteNotStartedControls } from '@/components/SiteStart';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { prettifyError } from '@/lib/pretty-error';
import { siteRuntime } from '@/lib/dashboard-model';
import { NODE_FRAMEWORKS, frameworkLabel, siteStackLabel, stackNamesSite } from '@/lib/framework';
import { noteRecentSite } from '@/lib/recent-sites';
import { phpRequirementSatisfied } from '@shared/php-requirement';
import { envkit } from '@/lib/envkit';
import { revealFolderLabelKey } from '@/lib/reveal-folder';
import { trackSiteOpen } from '@/lib/analytics';
import { groupSites, groupTitles, readCollapsedGroups, writeCollapsedGroups } from '@/lib/site-groups';
import { useStore } from '@/lib/store';
import { useMinuteNow, usagePillState, useSitesUsage } from '@/lib/site-usage';
import { sleepFocus } from '@/lib/sleep-focus';
import { sleepBlocker } from '@shared/site-sleep-rules';
import type { SiteUsageReport } from '@shared/site-usage-types';
import type { SiteDevInfo } from '@shared/site-dev-control';
import { SiteShareMark, useRunningShares } from '@/components/SiteShareMark';
import type { ForumCreateResult, ShareState } from '@shared/ipc';
import { siteDevView, siteScriptsPath, useSitesDevStatus } from '@/lib/site-dev';
import { SITE_GROUP_MAX_LENGTH, isValidSiteGroup, normalizeSiteGroup } from '../../../shared/site-group';
import { siteNotesPreview } from '../../../shared/site-notes';
import { useToast } from '@/lib/toast';
import { useSeenAfterVisit, useSeenFeature } from '@/lib/seen-feature';
import { useStuck } from '@/lib/use-stuck';
import { useScrollMemory } from '@/lib/scroll-memory';
import { cn } from '@/lib/utils';
import { hiddenCount, useHiddenItems, useShowHidden, visibleItems } from '@/lib/hidden-items';
import { readSiteOrder, readSiteSort, sortSites, SITE_SORTS, type SiteSort } from '@/lib/site-sort';
import { clearLegacyOrder, favoritesFirst, legacyOrderPatch, moveItem, readLegacyOrder, reorderWithin } from '@/lib/site-order';
import { SortableGrid } from '@/components/SortableGrid';
import { HiddenToggle } from '@/components/HiddenToggle';
import { offersWordPressSetup, readWordPressAdminForm, wordPressOutcomeToast } from '@/lib/blueprint-setup';
import {
  validateDbName,
  isInputRefusal,
  validateTablePrefix,
  validateGitUrl,
  validateSiteName,
  validateStarterKit,
  validateWordPressAdmin,
} from '@/lib/validate';
import { WORDPRESS_VERSION, sanitizeDbName, type WordPressVersions } from '../../../shared/wordpress';
import {
  WP_VERSION_PINNED,
  wordPressVersionOptions,
  wordPressVersionParam,
  wordPressVersionShown,
  wordPressVersionSnapped,
} from '@/lib/wordpress-versions';
import type { Blueprint } from '../../../shared/blueprints';
import type { Site } from '@/lib/types';
import type { SitesIntent } from '@/components/dashboard/HomeSites';
import { runningPhp } from '@/lib/site-php';
import { siteUrl } from '@/lib/site-url';
import { ExtensionDialogs } from '@/extensions/Part';
import { useSiteMenuExtras, type SiteMenuExtras } from '@/lib/site-menu';
import { copyText } from '@/lib/clipboard';
import { cardHasTerminal, firstTerminalCard } from '@/lib/site-card-terminal';
import { LARAVEL_KIT_OPTIONS, LaravelCreateFlow, LaravelKitPicker, type LaravelKitId } from '@/components/LaravelSetup';
import { LaravelRustCreateFlow } from '@/components/LaravelRustSetup';

/** A project auto-park found that nobody started: its card has Start. */
const isParked = (site: Site): boolean => site.not_ready === 'start' && !site.asleep && site.enabled !== false;

/** Filter key: the detected stack for generic PHP sites, else the serving framework. */
function techKey(site: Site): string {
  return site.stack && stackNamesSite(site)
    ? `stack:${site.stack.id}`
    : site.framework;
}

function techLabel(key: string, sites: Site[], t: TFunction): string {
  if (key.startsWith('stack:')) {
    const hit = sites.find((s) => techKey(s) === key);
    return hit ? siteStackLabel(hit, t).replace(/\s+\d+(\.\d+)*$/, '') : key.slice(6);
  }
  return frameworkLabel(key, t);
}

function matches(site: Site, q: string): boolean {
  if (!q) return true;
  return `${site.name} ${site.hostname} ${site.framework} ${site.stack?.label ?? ''} ${site.nodeStack?.label ?? ''} ${site.notes ?? ''}`.toLowerCase().includes(q);
}

const NODE_CREATE_OPTIONS = [
  { id: 'nextjs' as const, label: 'Next.js' },
  { id: 'nuxtjs' as const, label: 'Nuxt' },
  { id: 'vite' as const, label: 'React + Vite' },
  { id: 'angular' as const, label: 'Angular' },
  { id: 'node' as const, label: 'Node' },
];

// Memoized so re-renders of the Sites page (query keystrokes, modal state,
// unchanged status ticks) skip every card whose `site` object is unchanged.
// Memoization lives HERE, not in the card's frame — a memo around a component
// receiving fresh `children` elements every render can never bail out.
const SiteCard = memo(function SiteCard({
  site,
  defaultPhp,
  onCopied,
  onMove,
  onRemove,
  onDuplicate,
  duplicateNew = false,
  sleepNew = false,
  onSleepUsed,
  usage,
  onUsageChanged,
  dev,
  onDevChanged,
  devNew = false,
  onDevUsed,
  parkedNew = false,
  onParkedUsed,
  terminalNew = false,
  onTerminalUsed,
  now,
  share,
  hidden = false,
  onHide,
  drag,
  menuExtras,
}: {
  site: Site;
  /** The stack's default PHP version, shown for PHP sites that aren't pinned. */
  defaultPhp?: string;
  onCopied: (name: string) => void;
  onMove: (site: Site) => void;
  onRemove: (site: Site) => void;
  /** Sites → ⋯ → Duplicate… (absent in the classic app, which has no sites.clone). */
  onDuplicate?: (site: Site) => void;
  /** The menu item carries the "new" dot (feat-site-clone, not seen yet). */
  duplicateNew?: boolean;
  /** "Put to sleep" in the menu carries the "new" dot. */
  sleepNew?: boolean;
  onSleepUsed: () => void;
  /** Live background-process usage (Site Sleep); a stable object per unchanged reading. */
  usage?: SiteUsageReport;
  /** Re-read usage right away (after sleep/wake). */
  onUsageChanged: () => void;
  /** Dev control + Scripts availability (absent: no package.json, or not read yet). */
  dev?: SiteDevInfo;
  /** Re-read dev statuses right away (after a start/stop). */
  onDevChanged: () => void;
  /** This card carries the page's one "new" dot for the dev control. */
  devNew?: boolean;
  /** The dev control or its menu items were used (clears that dot). */
  onDevUsed?: () => void;
  /** This card carries the dot of a parked project's Start. */
  parkedNew?: boolean;
  onParkedUsed?: () => void;
  /** This card carries the page's one "new" dot for the Open terminal button. */
  terminalNew?: boolean;
  /** Open terminal was used (clears that dot). */
  onTerminalUsed?: () => void;
  /** The page's minute clock; only passed to cards that show a relative time. */
  now?: Date;
  /** This site's running public share, if any. */
  share?: ShareState;
  /** Hidden from the list (shown only while "Hidden (N)" is on): dimmed, menu offers Unhide. */
  hidden?: boolean;
  /** Hide (true) or unhide (false) this site; never stops or changes it. */
  onHide?: (name: string, hide: boolean) => void;
  /** The drag handle for the custom order: off with a reason while filtered. */
  drag?: { enabled: boolean; hint?: string };
  /** An extension's items for the ⋯ menu (one stable object from the page, so the memo holds). */
  menuExtras: SiteMenuExtras;
}) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const navigate = useNavigate();
  const showDevOutput = useShowDevOutput();
  const sleepMenuItems = useSleepMenuItems();
  const url = siteUrl(site);
  // #154: the first line of the site's notes, at a glance (full text on hover).
  const notesPreview = siteNotesPreview(site.notes);
  const disabled = site.enabled === false;
  const isNode = NODE_FRAMEWORKS.has(site.framework);
  const isProxy = site.framework === 'proxy';
  const phpVersion = isNode || isProxy || siteRuntime(site) === 'static' ? undefined : runningPhp(site, defaultPhp);
  // Composer's require.php vs the PHP this site actually runs on (pinned or default).
  const phpUnmet = phpRequirementSatisfied(site.stack?.phpRequirement, phpVersion) === false;
  const devServer = isNode && site.dev_server?.enabled ? site.dev_server : undefined;
  // Same availability rule as the Live reload section on the site page.
  const refused = site.not_ready === 'refused';
  const liveReloadEligible = !refused && !isNode && !isProxy && !site.custom_config && site.octane?.enabled !== true;
  const liveReloadOn = liveReloadEligible && site.live_reload?.enabled === true;
  // Site Sleep: every awake site gets the pill once the first usage reading is
  // in and something runs (an idle one says nothing here; its own page has it); "Put to sleep"
  // is disabled with its reason where the engine refuses it (shared sleepBlocker).
  const showUsage = !refused && !site.asleep && usage !== undefined && usagePillState(usage) !== 'idle';
  const sleepBlocked = sleepBlocker(site);
  // Dev process control (Node dev server / PHP `dev` script); an asleep site shows Wake instead.
  // A project auto-park found and nobody started has Start instead of both.
  const notStarted = isParked(site);
  const devStatus = !site.asleep && !notStarted && !refused ? dev?.dev ?? null : null;
  const awakeUntil = !site.asleep && site.resleep ? site.wake_until : undefined;
  // After the user's own Wake, the Wake button is gone: when no usage pill
  // mounted to take focus (it consumes the request first), the title link does.
  const titleRef = useRef<HTMLAnchorElement>(null);
  const titleId = useId();
  useEffect(() => {
    if (!site.asleep && sleepFocus.consume(site.name, 'awake')) titleRef.current?.focus();
  }, [site.asleep, site.name]);

  return (
    <li className={disabled || hidden ? 'opacity-60' : ''} data-hidden={hidden ? '' : undefined} data-sort-name={site.name}>
      <div className={cn(PANEL_CLASS, 'group relative flex h-full flex-col gap-3 overflow-hidden p-4 transition-colors hover:border-foreground/20 hover:bg-surface/60')}>
      {drag && (
        // Custom order: a grip in the card's start padding, shown on hover and focus.
        // Its name leaves the site out (described by the title link) so a text match on the
        // site's name never lands on it.
        <button
          type="button"
          data-drag-handle={site.name}
          aria-label={t('sites.order.handle')}
          aria-describedby={titleId}
          aria-disabled={drag.enabled ? undefined : true}
          title={drag.enabled ? t('sites.order.handleHint') : drag.hint}
          onClick={(e) => e.preventDefault()}
          className={cn(
            'absolute start-0 top-1/2 z-10 flex h-10 w-4 -translate-y-1/2 items-center justify-center rounded-e-md text-text-muted opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
            drag.enabled ? 'cursor-grab touch-none hover:bg-foreground/[0.06] hover:text-foreground active:cursor-grabbing' : 'cursor-not-allowed opacity-0 group-hover:opacity-50',
          )}
        >
          <Icon name="grip" size={12} aria-hidden />
        </button>
      )}
      {/* Beside the link, not in it: a button can't sit inside a link. */}
      {share && <SiteShareMark share={share} className="absolute end-3 top-3 z-10" />}
      <Link ref={titleRef} id={titleId} to={`/sites/${encodeURIComponent(site.name)}`} className={cn('min-w-0', share && 'pe-7')}>
        <div className="flex items-start gap-3">
          <span className="flex size-10 shrink-0 items-center justify-center rounded-lg border border-border/60 bg-surface/50">
            <SiteIcon site={site} size={22} />
          </span>
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-2">
              <span className="truncate font-semibold text-foreground">{site.hostname}</span>
              {disabled && (
                <StatusPill state="muted" className="shrink-0">
                  {t('sites.disabled')}
                </StatusPill>
              )}
              {hidden && (
                <span className="inline-flex shrink-0 text-text-muted" title={t('sites.hide.mark')}>
                  <Icon name="eyeOff" size={14} aria-hidden="true" />
                  <span className="sr-only">{t('sites.hide.mark')}</span>
                </span>
              )}
              {site.publicHosts && (site.publicNames?.length ?? 0) > 0 && (
                <Badge tone="warning" className="shrink-0">
                  <span title={t('siteDetail.publicDomain.badgeTitle', { names: (site.publicNames ?? []).join(', ') })}>
                    {t('siteDetail.publicDomain.badge')}
                  </span>
                </Badge>
              )}
            </div>
            {/* Meta line: framework, then the machine values (PHP / dev port) in mono. */}
            <p className="mt-0.5 flex min-w-0 items-center gap-1.5 text-xs text-text-secondary">
              <span className="truncate">{siteStackLabel(site, t)}</span>
              {phpVersion && (
                <>
                  <span aria-hidden className="text-text-muted">·</span>
                  <span
                    className={cn('shrink-0 font-mono', phpUnmet && 'text-warning')}
                    title={phpUnmet ? t('sites.phpRequirementUnmet', { requirement: site.stack?.phpRequirement ?? '', version: phpVersion }) : undefined}
                  >
                    {t('sites.phpVersion', { version: phpVersion })}
                    {phpUnmet && <span aria-hidden> ⚠</span>}
                  </span>
                </>
              )}
              {site.not_ready && !refused && !site.asleep && !notStarted && (
                <>
                  <span aria-hidden className="text-text-muted">·</span>
                  <span className="shrink-0 text-warning" title={t(site.not_ready === 'start' ? 'sites.parked.hint' : 'sites.notReady.hint')}>
                    {t(`sites.notReady.${site.not_ready}`)}
                  </span>
                </>
              )}
              {devServer && (
                <>
                  <span aria-hidden className="text-text-muted">·</span>
                  <span className="shrink-0 font-mono">
                    {devServer.mode === 'prod' ? `prod${devServer.prod_port ? ` :${devServer.prod_port}` : ''}` : `dev :${devServer.port ?? 'auto'}`}
                  </span>
                </>
              )}
              {isProxy && (
                <>
                  <span aria-hidden className="text-text-muted">·</span>
                  <span className="shrink-0 font-mono" dir="ltr">→ 127.0.0.1:{site.proxy_port ?? '?'}</span>
                </>
              )}
            </p>
            <p
              className="mt-1 truncate font-mono rtl:text-right text-2xs text-text-muted"
              title={isProxy ? `http://127.0.0.1:${site.proxy_port ?? ''}` : site.doc_root}
              dir="ltr"
            >
              {isProxy ? `http://127.0.0.1:${site.proxy_port ?? ''}` : site.doc_root}
            </p>
            {notesPreview && (
              <p className="mt-1 truncate text-xs text-text-secondary" title={site.notes} dir="auto">
                {notesPreview}
              </p>
            )}
          </div>
        </div>
      </Link>
      {refused ? (
        <SiteRefusedControls siteName={site.name} root={site.root} why={site.refused_why} onRemove={() => onRemove(site)} />
      ) : site.asleep ? (
        <SiteAsleepControls siteName={site.name} asleepSince={site.asleep_since} onChanged={onUsageChanged} now={now} />
      ) : notStarted ? (
        <SiteNotStartedControls siteName={site.name} isNew={parkedNew} onUsed={onParkedUsed} onChanged={onDevChanged} />
      ) : showUsage || devStatus || awakeUntil ? (
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          {awakeUntil && <SiteAwakeUntil siteName={site.name} until={awakeUntil} onChanged={onUsageChanged} />}
          {showUsage && (
            <SiteUsagePill
              siteName={site.name}
              usage={usage}
              sleepBlocked={sleepBlocked}
              nginxExtra={Boolean(site.nginx_extra?.trim())}
              onChanged={onUsageChanged}
              now={now}
            />
          )}
          {devStatus && (
            <SiteDevControl
              siteName={site.name}
              status={devStatus}
              devServerEnabled={site.dev_server?.enabled === true}
              onChanged={onDevChanged}
              onUsed={onDevUsed}
            />
          )}
          {devStatus && devNew && <NewDot title={t('nav.newFeature')} />}
        </div>
      ) : null}
      {/* The narrowest window's card is a few pixels short of six buttons: closer together, the icon buttons narrower. */}
      <div className="@container mt-auto">
      <div className="flex flex-wrap items-center gap-1.5 @max-[19rem]:gap-1 @max-[19rem]:[&_button[aria-label]]:w-8">
        <Button
          size="sm"
          variant="outline"
          className="me-1 h-9 @max-[19rem]:me-0 @max-[19rem]:px-2"
          busy={isBusy(`open-${site.name}`)}
          title={t('sites.openHttps')}
          disabled={disabled}
          onClick={() =>
            runAction({
              key: `open-${site.name}`,
              label: t('dashboard.openSite'),
              successToast: false,
              run: () => {
                noteRecentSite(site.name);
                trackSiteOpen(site.framework, url);
                return envkit.shell.openExternal(url);
              },
            })
          }
        >
          <Icon name="external" size={14} />
          {t('dashboard.sites.open')}
        </Button>
        <IconButton
          busy={isBusy(`fav-${site.name}`)}
          tone="primary"
          label={site.favorite ? t('sites.unfavorite') : t('sites.favorite')}
          aria-pressed={site.favorite}
          className={site.favorite ? 'text-warning hover:text-warning' : ''}
          onClick={() =>
            runAction({
              key: `fav-${site.name}`,
              label: site.favorite ? t('siteDetail.unfavoriteSite') : t('siteDetail.favoriteSite'),
              // The star itself shows the result: no pending and "completed" toast pair per click.
              startToast: false,
              successToast: false,
              run: async () => {
                await envkit.sitesActions.setFavorite(site.name, !site.favorite);
                await refresh();
              },
            })
          }
        >
          <Icon name={site.favorite ? 'starFilled' : 'star'} />
        </IconButton>
        <IconButton
          busy={isBusy(`copy-${site.name}`)}
          label={t('sites.copyUrl')}
          onClick={() =>
            runAction({
              key: `copy-${site.name}`,
              startToast: false,
              successMessage: t('sites.urlCopied'),
              run: async () => {
                if (!(await copyText(url))) throw new Error(t('sites.copyFailed'));
                onCopied(site.name);
              },
            })
          }
        >
          <Icon name="copy" />
        </IconButton>
        <IconButton
          busy={isBusy(`editor-${site.name}`)}
          label={t('sites.openInEditor')}
          onClick={() =>
            runAction({
              key: `editor-${site.name}`,
              label: t('sites.openInEditor'),
              successToast: false,
              run: () => {
                noteRecentSite(site.name);
                return envkit.site.openInEditor(site.name);
              },
            })
          }
        >
          <Icon name="code" />
        </IconButton>
        {/* Open terminal without going to the site page; the
            site page shows it for every site but a proxy, and so does the card. */}
        {cardHasTerminal(site) && (
          <span className="relative inline-flex shrink-0">
            <IconButton
              busy={isBusy(`terminal-${site.name}`)}
              label={t('siteDetail.openTerminal')}
              onClick={() => {
                onTerminalUsed?.();
                void runAction({
                  key: `terminal-${site.name}`,
                  label: t('siteDetail.openTerminal'),
                  successToast: false,
                  run: () => envkit.site.terminal(site.name),
                });
              }}
            >
              <Icon name="terminal" />
            </IconButton>
            {/* On the button's corner: loose in the row it read as a status light. */}
            {terminalNew && <NewDot className="pointer-events-none absolute -end-0.5 -top-0.5" title={t('nav.newFeature')} />}
          </span>
        )}
        {/* Secondary + destructive actions live behind "⋯" so Remove isn't the
            loudest thing on every card. */}
        <OverflowMenu
          className="ms-auto"
          label={t('sites.moreActions')}
          onOpen={menuExtras.onOpen}
          items={[
            // Live reload lives halfway down Site → Overview, where people didn't
            // find it (#128); the card menu is where they looked.
            ...(liveReloadEligible
              ? [
                  {
                    id: 'live-reload',
                    label: liveReloadOn ? t('sites.liveReloadOff') : t('sites.liveReloadOn'),
                    icon: 'refresh' as const,
                    onSelect: () =>
                      void runAction({
                        key: `live-reload-${site.name}`,
                        label: t('siteDetail.liveReload.title'),
                        successMessage: liveReloadOn
                          ? t('siteDetail.liveReload.disabled')
                          : t('siteDetail.liveReload.enabled'),
                        run: async () => {
                          await envkit.sitesActions.setLiveReload(site.name, { enabled: !liveReloadOn });
                          await refresh();
                        },
                      }),
                  },
                ]
              : []),
            // Dev output + Scripts: the in-app script runner lives on the site
            // page, which list users didn't find.
            ...(devStatus && siteDevView(devStatus).canShowOutput
              ? [
                  {
                    id: 'dev-output',
                    label: t('sites.dev.showOutput'),
                    icon: 'log' as const,
                    onSelect: () => {
                      onDevUsed?.();
                      showDevOutput(site.name, devStatus);
                    },
                  },
                ]
              : []),
            ...(dev?.hasScripts
              ? [
                  {
                    id: 'scripts',
                    label: t('siteDetail.nav.scripts'),
                    icon: 'terminal' as const,
                    onSelect: () => {
                      onDevUsed?.();
                      navigate(siteScriptsPath(site.name));
                    },
                  },
                ]
              : []),
            // Open folder lived only on the site page; people looked for it here.
            ...(isProxy
              ? []
              : [
                  {
                    id: 'folder',
                    label: t(revealFolderLabelKey(envkit.platform)),
                    icon: 'folder' as const,
                    onSelect: () =>
                      void runAction({
                        key: `explorer-${site.name}`,
                        label: t(revealFolderLabelKey(envkit.platform)),
                        successToast: false,
                        run: () => envkit.site.openInExplorer(site.name),
                      }),
                  },
                ]),
            // The usage pill has it too, but only while something runs in the background.
            ...sleepMenuItems(site, { isNew: sleepNew, onUsed: onSleepUsed, onChanged: onUsageChanged }),
            // Enable/disable lived only in Site → Configuration, so users read it
            // as missing for linked sites; every registered site supports it.
            {
              id: 'enabled',
              label: disabled ? t('siteDetail.enableSite') : t('siteDetail.disableSite'),
              icon: disabled ? ('play' as const) : ('stop' as const),
              onSelect: () =>
                void runAction({
                  key: `site-enabled-${site.name}`,
                  label: disabled ? t('siteDetail.enableSite') : t('siteDetail.disableSite'),
                  successMessage: disabled ? t('siteDetail.siteEnabled') : t('siteDetail.siteDisabled'),
                  run: async () => {
                    await envkit.sitesActions.setEnabled(site.name, disabled);
                    await refresh();
                  },
                }),
            },
            {
              id: 'move',
              label: t('sites.groups.moveTo'),
              icon: 'layers',
              onSelect: () => onMove(site),
            },
            // A copy with its own folder, database and address (WordPress: URLs moved too).
            ...(onDuplicate && !isProxy && !refused
              ? [
                  {
                    id: 'duplicate',
                    label: t('sites.cloneDialog.menu'),
                    icon: 'duplicate' as const,
                    newDot: duplicateNew ? t('nav.newFeature') : undefined,
                    onSelect: () => onDuplicate(site),
                  },
                ]
              : []),
            ...(refused ? [] : menuExtras.items({ name: site.name, isProxy })),
            // Hide only takes the site out of the lists; it keeps running as it is.
            ...(onHide
              ? [
                  {
                    id: 'hide',
                    label: hidden ? t('sites.hide.unhide') : t('sites.hide.hide'),
                    icon: hidden ? ('eye' as const) : ('eyeOff' as const),
                    onSelect: () => onHide(site.name, !hidden),
                  },
                ]
              : []),
            {
              id: 'remove',
              label: t('common.remove'),
              icon: 'dismiss',
              danger: true,
              onSelect: () => onRemove(site),
            },
          ]}
        />
      </div>
      </div>
      </div>
    </li>
  );
});

const SITE_GRID = 'grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-3';

/**
 * One collapsible band of the Sites page: a header row (chevron · folder ·
 * title · count · hairline · optional menu) over the card grid. `title = null`
 * is the trailing "Ungrouped" band, which only appears once a real group exists.
 */
function SiteGroupSection({
  title,
  count,
  collapsed,
  onToggle,
  menu,
  children,
}: {
  title: string | null;
  count: number;
  collapsed: boolean;
  onToggle: () => void;
  menu?: ReactNode;
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const headingId = useId();
  const panelId = useId();
  return (
    <section aria-labelledby={headingId}>
      <div className="mb-3 flex items-center gap-2">
        <h2 className="min-w-0">
          <button
            type="button"
            aria-expanded={!collapsed}
            aria-controls={panelId}
            title={collapsed ? t('sites.groups.expand') : t('sites.groups.collapse')}
            onClick={onToggle}
            className="-mx-1.5 flex min-w-0 items-center gap-2 rounded-md px-1.5 py-1 text-start transition-colors hover:bg-surface focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
          >
            <Icon
              name="chevronDown"
              size={14}
              className={cn('shrink-0 text-text-muted transition-transform', collapsed && '-rotate-90 rtl:rotate-90')}
            />
            <Icon
              name="folder"
              size={15}
              className={cn('shrink-0', title ? 'text-text-secondary' : 'text-text-muted')}
            />
            <span
              id={headingId}
              className={cn('truncate text-sm font-semibold', title ? 'text-foreground' : 'text-text-secondary')}
            >
              {title ?? t('sites.groups.ungrouped')}
            </span>
            <span className="shrink-0 text-xs font-normal text-text-muted">
              {count === 1 ? t('sites.groups.countOne') : t('sites.groups.count', { count })}
            </span>
          </button>
        </h2>
        <span className="h-px min-w-4 flex-1 bg-border" aria-hidden />
        {menu}
      </div>
      {!collapsed && <div id={panelId}>{children}</div>}
    </section>
  );
}

/**
 * "Finish the setup for me" toggle + the WordPress admin fields, shared by the
 * WordPress and blueprint dialogs. The input names are what
 * readWordPressAdminForm reads.
 */
function WordPressAdminFields({
  enabled,
  onToggle,
}: {
  enabled: boolean;
  onToggle: (next: boolean) => void;
}) {
  const { t } = useTranslation();
  return (
    <>
      <div className="flex flex-col gap-1.5">
        <Toggle label={t('sites.wpAutoInstall')} checked={enabled} onChange={onToggle} />
        <p className="text-xs text-text-muted">{t('sites.wpAutoInstallHint')}</p>
      </div>
      {enabled && (
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <Field label={t('sites.wpSiteTitle')}>
            <Input name="title" placeholder="My Blog" autoComplete="off" />
          </Field>
          <Field label={t('sites.wpAdminUser')}>
            <Input name="adminUser" placeholder="admin" autoComplete="off" spellCheck={false} />
          </Field>
          <Field label={t('sites.wpAdminPassword')}>
            <PasswordInput name="adminPassword" autoComplete="new-password" />
          </Field>
          <Field label={t('sites.wpAdminEmail')}>
            <Input
              name="adminEmail"
              type="email"
              placeholder="you@example.com"
              autoComplete="off"
              spellCheck={false}
            />
          </Field>
        </div>
      )}
    </>
  );
}

/**
 * The in-progress state of a create dialog: live output plus an explicit
 * Cancel. Closing the dialog never cancels — only this button does.
 */
function CreateProgress({
  message,
  note,
  cancelling,
  onCancel,
}: {
  message: string;
  note?: string;
  cancelling: boolean;
  onCancel: () => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-center gap-2 text-sm text-foreground" role="status">
        <Spinner />
        {cancelling ? t('sites.cancellingProject') : t('sites.creatingProject')}
      </div>
      <pre className="max-h-44 overflow-auto rounded-lg border border-border bg-background/60 p-3 font-mono text-xs text-text-secondary">
        {message}
      </pre>
      {note ? <p className="text-xs text-text-muted">{note}</p> : null}
      <div className="flex justify-end">
        <Button type="button" variant="danger" onClick={onCancel} disabled={cancelling}>
          {cancelling ? t('sites.cancellingProject') : t('sites.cancelCreate')}
        </Button>
      </div>
    </div>
  );
}

export function Sites() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const toast = useToast();
  const navigate = useNavigate();
  const location = useLocation();
  const { status, config, refresh } = useStore();
  const allSites = status?.sites ?? [];
  // Hidden sites are left out unless "Hidden (N)" is on; everything below
  // (filters, counts, groups, empty states) works on this list.
  const hiddenItems = useHiddenItems(config?.general, envkit.settings.save, refresh);
  const hiddenN = useMemo(() => hiddenCount(allSites, (s) => s.name, hiddenItems.sites), [allSites, hiddenItems.sites]);
  const [showHidden, setShowHidden] = useShowHidden('sites', hiddenN);
  const sites = useMemo(
    () => visibleItems(allSites, (s) => s.name, hiddenItems.sites, showHidden),
    [allSites, hiddenItems.sites, showHidden],
  );
  // The order, saved in config; shown at once, before the save comes back.
  const [sortPick, setSortPick] = useState<SiteSort | null>(null);
  const sort = sortPick ?? readSiteSort(config?.general?.sites_sort);
  // Custom order: dragged by hand, saved in config (`sites_sort = "custom"`,
  // `sites_order`); shown at once, before the save comes back.
  const [orderPick, setOrderPick] = useState<string[] | null>(null);
  const customOrder = useMemo(() => orderPick ?? readSiteOrder(config?.general?.sites_order), [orderPick, config?.general?.sites_order]);
  // An order an earlier build kept in localStorage moves into config once, then goes.
  const legacyMoved = useRef(false);
  useEffect(() => {
    if (legacyMoved.current || !config?.general) return;
    legacyMoved.current = true;
    const patch = legacyOrderPatch(readLegacyOrder(), readSiteOrder(config.general.sites_order));
    if (!patch) {
      clearLegacyOrder();
      return;
    }
    void envkit.settings
      .save({ general: patch })
      .then(() => {
        clearLegacyOrder();
        return refresh();
      })
      .catch(() => undefined);
  }, [config?.general, refresh]);
  const orderFeature = useSeenFeature('feat-sites-custom-order');
  // One-click Laravel (New project → Laravel installs, configures, migrates and serves).
  const laravelOneClickSeen = useSeenFeature('feat-laravel-one-click');
  // Laravel for Rust (beta): New project → Laravel (Rust).
  const laravelRustSeen = useSeenFeature('feat-laravel-rust-menu');
  // Laravel for Go (beta): New project → Laravel (Go).
  const laravelGoSeen = useSeenFeature('feat-laravel-go-menu');
  // Forums (#233): New project → Flarum / phpBB; NEW until one of them is opened.
  const forumsSeen = useSeenFeature('feat-sites-new-forums');
  // HydePHP (#269): New project → HydePHP.
  const hydeSeen = useSeenFeature('feat-sites-new-hyde');
  const hideSortFeature = useSeenFeature('feat-sites-hide-sort');
  const [stickyRef, stuck] = useStuck<HTMLDivElement>();
  // Come back from a site at the same place in the list (#195).
  const scrollRef = useScrollMemory<HTMLDivElement>('sites', sites.length > 0);

  const [query, setQuery] = useState('');
  const [, setCopied] = useState('');
  const [laravelOpen, setLaravelOpen] = useState(false);
  const [laravelRustOpen, setLaravelRustOpen] = useState(false);
  const [laravelGoOpen, setLaravelGoOpen] = useState(false);
  const [laravelKit, setLaravelKit] = useState<LaravelKitId>('default');
  const [laravelKitCustom, setLaravelKitCustom] = useState('');
  const [linkOpen, setLinkOpen] = useState(false);
  const [cloneOpen, setCloneOpen] = useState(false);
  const [linkSource, setLinkSource] = useState<string | null>(null);
  const [linking, setLinking] = useState(false);
  // The group waiting on the "Ungroup all" confirmation, if any.
  const [ungroupTarget, setUngroupTarget] = useState<string | null>(null);
  const [laravelErr, setLaravelErr] = useState<string | null>(null);
  const [ciOpen, setCiOpen] = useState(false);
  const [ciErr, setCiErr] = useState<string | null>(null);
  const [brOpen, setBrOpen] = useState(false);
  const [brErr, setBrErr] = useState<string | null>(null);
  const [hydeOpen, setHydeOpen] = useState(false);
  const [hydeErr, setHydeErr] = useState<string | null>(null);
  const [forumKind, setForumKind] = useState<'flarum' | 'phpbb' | null>(null);
  const [forumErr, setForumErr] = useState<string | null>(null);
  // What the forum form held at the last Create: the form unmounts while the create runs, so a
  // failed create brings it back with these values instead of empty fields.
  const [forumDraft, setForumDraft] = useState<{ kind: 'flarum' | 'phpbb'; name: string; title: string; user: string; password: string; email: string } | null>(null);
  const [wpOpen, setWpOpen] = useState(false);
  // Read by the create's error path: a refusal is shown in the dialog only while it is still open.
  const wpOpenRef = useRef(false);
  wpOpenRef.current = wpOpen;
  const [wpErr, setWpErr] = useState<string | null>(null);
  const [wpAuto, setWpAuto] = useState(true);
  const [wpName, setWpName] = useState('');
  // New project → WordPress → Version (Rust app only; issue #196, new in 0.34.0-beta.12).
  // Starts on the pinned release, so an untouched picker creates what it always did.
  const wpVersionsApi = envkit.sitesActions.wordpressVersions;
  const [wpVersion, setWpVersion] = useState(WP_VERSION_PINNED);
  const [wpVersions, setWpVersions] = useState<WordPressVersions | null>(null);
  const wpVersionFeature = useSeenFeature('feat-site-wp-version');
  // New project → WordPress → Table prefix (Rust app only, issue #262; gated like Version).
  const wpPrefixFeature = useSeenFeature('feat-site-wp-table-prefix');
  // Each open starts on the pinned release with a fresh list (a version picked last time is not
  // carried over; offline it would not even be offered).
  useEffect(() => {
    setWpVersion(WP_VERSION_PINNED);
    setWpVersions(null);
    if (!wpOpen || !wpVersionsApi) return;
    let live = true;
    wpVersionsApi()
      .then((v) => live && setWpVersions(v))
      .catch(() => live && setWpVersions({ pinned: WORDPRESS_VERSION, latest: null, versions: [], error: 'unavailable' }));
    return () => {
      live = false;
    };
  }, [wpOpen, wpVersionsApi]);
  const wpPinned = wpVersions?.pinned ?? WORDPRESS_VERSION;
  const wpVersionOptions = useMemo(() => wordPressVersionOptions(wpPinned, wpVersions, t), [wpPinned, wpVersions, t]);
  // What is really chosen: the pick while it is still offered, else the pinned release.
  const wpVersionChoice = wordPressVersionSnapped(wpVersion, wpVersionOptions);
  const [bpOpen, setBpOpen] = useState(false);
  const [bpErr, setBpErr] = useState<string | null>(null);
  const [bpList, setBpList] = useState<Blueprint[]>([]);
  const [bpId, setBpId] = useState('');
  const [bpName, setBpName] = useState('');
  const [bpAuto, setBpAuto] = useState(true);
  /** Whether the selected blueprint's zip ships a db/*.sql dump (null = unknown). */
  const [bpInspect, setBpInspect] = useState<{ id: string; hasSqlDump: boolean } | null>(null);
  const [cloneErr, setCloneErr] = useState<string | null>(null);
  const cloneOpenRef = useRef(false);
  useEffect(() => {
    cloneOpenRef.current = cloneOpen;
    if (cloneOpen) setCloneErr(null);
  }, [cloneOpen]);
  const [creating, setCreating] = useState(false);
  // A Laravel create dialog on its "live" screen.
  const [flowDone, setFlowDone] = useState(false);
  // The error sits under the long note: in a small window it can be below the fold, so it scrolls
  // into view when it appears (after a failed create too, once the form is back). Focus stays
  // where it was; role=alert announces it.
  const forumErrRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!forumErr || creating) return;
    const raf = window.requestAnimationFrame(() => forumErrRef.current?.scrollIntoView({ block: 'nearest' }));
    return () => window.cancelAnimationFrame(raf);
  }, [forumErr, creating]);
  const [createMsg, setCreateMsg] = useState('');
  /** The running create's id (what Cancel sends) and whether a cancel is underway. */
  const createOpId = useRef<string | null>(null);
  const [cancelling, setCancelling] = useState(false);
  const cancellingRef = useRef(false);
  const [nodeOpen, setNodeOpen] = useState(false);
  const [nodeErr, setNodeErr] = useState<string | null>(null);
  const [nodeFramework, setNodeFramework] = useState<
    'nextjs' | 'nuxtjs' | 'vite' | 'angular' | 'node'
  >('nextjs');
  const [emptyOpen, setEmptyOpen] = useState(false);
  const [emptyErr, setEmptyErr] = useState<string | null>(null);
  const [proxyOpen, setProxyOpen] = useState(false);
  const [proxyErr, setProxyErr] = useState<string | null>(null);
  const [newMenuOpen, setNewMenuOpen] = useState(false);
  // The New project picker dialog replaced the dropdown; NEW until opened once.
  const newPickerFeature = useSeenFeature('feat-sites-new-project-picker');
  const [removeTarget, setRemoveTarget] = useState<Site | null>(null);
  const [tech, setTech] = useState('');
  // `moveTarget` survives close so the modal keeps its title through the exit animation.
  const [moveTarget, setMoveTarget] = useState<Site | null>(null);
  const [moveOpen, setMoveOpen] = useState(false);
  const [renameFrom, setRenameFrom] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState('');
  const [renaming, setRenaming] = useState(false);
  // Collapse is a viewing preference (localStorage), not site data.
  const [collapsed, setCollapsed] = useState<Set<string>>(() => readCollapsedGroups());
  const [projectRoots, setProjectRoots] = useState<{ primary: string; extra: string[] } | null>(
    null,
  );
  const [createTargetDir, setCreateTargetDir] = useState('');

  const loadProjectRoots = useCallback(async () => {
    try {
      const roots = await envkit.settings.listProjectRoots();
      setProjectRoots(roots);
      setCreateTargetDir((prev) => {
        const all = [roots.primary, ...roots.extra];
        if (prev && all.includes(prev)) return prev;
        return roots.primary;
      });
    } catch {
      // ignore — create still defaults to primary via IPC
    }
  }, []);

  useEffect(() => {
    void loadProjectRoots();
  }, [loadProjectRoots]);

  const selectedBp = bpList.find((b) => b.id === bpId);
  // A WordPress blueprint without a db/*.sql dump still needs WordPress's own
  // install step, so the dialog asks for the admin fields — look inside the zip
  // once per selection to know which case this is.
  useEffect(() => {
    setBpInspect(null);
    if (!selectedBp || selectedBp.kind !== 'wordpress' || !selectedBp.createDatabase) return;
    let live = true;
    const { id, zipPath } = selectedBp;
    envkit.blueprints
      .inspect(zipPath)
      .then((info) => {
        if (live) setBpInspect({ id, hasSqlDump: info.hasSqlDump });
      })
      .catch(() => {
        if (live) setBpInspect(null);
      });
    return () => {
      live = false;
    };
  }, [selectedBp]);
  const bpInspectCurrent = bpInspect?.id === bpId ? bpInspect : null;
  const bpOffersWordPress = offersWordPressSetup(selectedBp, bpInspectCurrent);

  /** One toast for how far a WordPress install got — both create dialogs use it. */
  const toastWordPressOutcome = (
    wp: Parameters<typeof wordPressOutcomeToast>[0],
    suffix?: string,
  ) => {
    const { tone, key, url } = wordPressOutcomeToast(wp);
    const message = t(key, { url });
    toast[tone](suffix ? `${message} — ${suffix}` : message);
  };

  const allCreateRoots = projectRoots
    ? [projectRoots.primary, ...projectRoots.extra]
    : status?.projectsDir
      ? [status.projectsDir]
      : [];
  const createDestDir = createTargetDir || projectRoots?.primary || status?.projectsDir || '…';

  // Create a project in any folder (a new WordPress site otherwise goes to the
  // default folder, and pointing its document root elsewhere leaves two copies). The
  // picked folder becomes a project root (validated like Settings → Paths → Add folder),
  // so the engine's "configured roots only" rule still holds.
  // New in 0.33.0-beta.53: create a project in any folder.
  const otherFolderNew = useSeenFeature('feat-sites-create-other-folder');
  const pickCreateFolder = () =>
    runAction({
      key: 'create-pick-root',
      label: t('sites.projectRootOther'),
      successToast: false,
      run: async () => {
        const dir = await envkit.dialog.pickDirectory();
        if (!dir) return;
        const same = (a: string, b: string) =>
          a.replace(/[\\/]+$/, '').toLowerCase() === b.replace(/[\\/]+$/, '').toLowerCase();
        let roots = await envkit.settings.listProjectRoots();
        let match = [roots.primary, ...roots.extra].find((r) => same(r, dir));
        if (!match) {
          await envkit.settings.addProjectRoot(dir);
          roots = await envkit.settings.listProjectRoots();
          match = [roots.primary, ...roots.extra].find((r) => same(r, dir)) ?? roots.extra[roots.extra.length - 1];
          toast.success(t('settings.paths.extraRootAdded'));
        }
        setProjectRoots(roots);
        if (match) setCreateTargetDir(match);
      },
    });

  // The hint under it: where the new project is served from (a forum names its own).
  const projectRootFieldWith = (hint: string) => (
    <div className="flex flex-col gap-1.5 text-sm">
      <span className="font-medium text-foreground">{t('sites.projectRoot')}</span>
      <div className="flex min-w-0 items-center gap-2">
        <Dropdown
          value={createDestDir}
          onChange={setCreateTargetDir}
          ariaLabel={t('sites.projectRoot')}
          className="min-w-0 flex-1"
          dir="ltr"
          options={(allCreateRoots.length ? allCreateRoots : [createDestDir]).map((dir) => ({
            value: dir,
            label: projectRoots && dir === projectRoots.primary ? `${dir} (${t('sites.projectRootPrimary')})` : dir,
          }))}
        />
        <Button
          size="sm"
          className="shrink-0"
          onClick={() => {
            otherFolderNew.markSeen();
            void pickCreateFolder();
          }}
        >
          {t('sites.projectRootOther')}
          {!otherFolderNew.seen && <NewDot className="ms-1.5" title={t('nav.newFeature')} />}
        </Button>
      </div>
      <Hint className="text-xs">{hint}</Hint>
    </div>
  );
  const projectRootField = projectRootFieldWith(t('sites.projectRootHint'));

  const q = query.trim().toLowerCase();
  // Site Sleep usage: ONE poller for the whole page (10 s, paused while hidden);
  // bumping the key re-reads right away after a sleep/wake.
  const [usageKey, setUsageKey] = useState(0);
  const usage = useSitesUsage(usageKey);
  // Dev control statuses: one poller for the page (4 s, paused while hidden).
  const [devKey, setDevKey] = useState(0);
  const devStatus = useSitesDevStatus(devKey);
  // Only the orders that read the live polls re-sort on their ticks.
  const sortUsage = sort === 'recent' || sort === 'running' ? usage : null;
  const sortDev = sort === 'running' ? devStatus : null;
  // Memoized: this re-runs on every keystroke AND every status tick otherwise.
  const visible = useMemo(
    () =>
      sortSites(
        sites.filter((s) => matches(s, q) && (!tech || techKey(s) === tech)),
        sort,
        {
          lastVisit: (name) => sortUsage?.[name]?.lastVisit,
          running: (name) => (sortUsage?.[name]?.running ?? 0) > 0 || sortDev?.[name]?.dev?.state === 'running',
          framework: (site) => techLabel(techKey(site as Site), sites, t),
          order: customOrder,
        },
      ),
    [sites, q, tech, sort, sortUsage, sortDev, customOrder, t],
  );
  const onHide = useCallback(
    (name: string, hide: boolean) => {
      hideSortFeature.markSeen();
      void runAction({
        key: `hide-site-${name}`,
        label: hide ? t('sites.hide.hide') : t('sites.hide.unhide'),
        successMessage: hide ? t('sites.hide.hidden', { name }) : t('sites.hide.shown', { name }),
        startToast: false,
        run: () => hiddenItems.setHidden('sites', name, hide),
      });
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [hiddenItems.setHidden, runAction, t],
  );
  const pickSort = (next: SiteSort) => {
    hideSortFeature.markSeen();
    if (next === 'custom') orderFeature.markSeen();
    setSortPick(next);
    void runAction({
      key: 'sites-sort',
      label: t('sites.sort.aria'),
      successToast: false,
      startToast: false,
      run: async () => {
        try {
          await envkit.settings.save({ general: { sites_sort: next } });
          await refresh();
        } finally {
          // Saved or refused, the config is the truth again: a failed save must not stay on screen,
          // and a later change made elsewhere (CLI, MCP) has to show.
          setSortPick((cur) => (cur === next ? null : cur));
        }
      },
    });
  };
  const filtering = Boolean(q || tech);
  // Drag a card to arrange the list by hand: the shown order becomes the custom one. Off while
  // a search or filter narrows the list (a move among some cards has no clear place in all).
  const canDrag = !filtering && sites.length > 1;
  const dragProp = useMemo(
    () => (sites.length > 1 ? { enabled: canDrag, hint: canDrag ? undefined : t('sites.order.filteredHint') } : undefined),
    [canDrag, sites.length, t],
  );
  // Sections are computed over the FILTERED list, so an emptied group simply
  // disappears while searching; the picker offers every title that exists.
  const grouped = useMemo(() => groupSites(visible), [visible]);
  const allGroupTitles = useMemo(() => groupTitles(sites), [sites]);
  // A drag or keyboard move inside one band (a group, or the ungrouped sites; moving between
  // groups is Move to group's job). Favorites stay on top in every order, so a move that would put
  // a site above a favorite (or a favorite below a site) is refused and said so.
  const moveIn = (band: readonly Site[]) => (from: number, to: number): boolean => {
    const moved = moveItem(band, from, to);
    if (!favoritesFirst(moved, (x) => x.favorite === true)) {
      toast.info(t('sites.order.favoritesFirst'));
      return false;
    }
    const shown = [...grouped.groups.flatMap((g) => g.sites), ...grouped.ungrouped].map((x) => x.name);
    const known = new Set(allSites.map((x) => x.name));
    const next = reorderWithin(shown, moved.map((x) => x.name), customOrder.filter((n) => known.has(n)));
    orderFeature.markSeen();
    hideSortFeature.markSeen();
    setOrderPick(next);
    setSortPick('custom');
    void runAction({
      key: 'sites-order',
      label: t('sites.sort.aria'),
      successToast: false,
      startToast: false,
      run: async () => {
        try {
          await envkit.settings.save({ general: { sites_sort: 'custom', sites_order: next } });
          await refresh();
        } finally {
          // Config has it now (or the save failed): read both from there again, so a refused
          // order does not stay on screen (and a removed site drops out there).
          setOrderPick((cur) => (cur === next ? null : cur));
          setSortPick(null);
        }
      },
    });
    return true;
  };
  const defaultPhp = status?.bundledServices?.find((b) => b.id === 'php')?.installedVersion;
  const onMove = useCallback((site: Site) => {
    setMoveTarget(site);
    setMoveOpen(true);
  }, []);
  const onRemove = useCallback((site: Site) => setRemoveTarget(site), []);
  // Sites → ⋯ → Duplicate… (new app only); the dot goes once the dialog has been opened.
  const [cloneTarget, setCloneTarget] = useState<Site | null>(null);
  const cloneFeature = useSeenFeature('feat-site-clone');
  const sleepFeature = useSeenFeature(SLEEP_MENU_FEATURE_ID);
  const markCloneSeen = cloneFeature.markSeen;
  const onDuplicate = useCallback(
    (site: Site) => {
      markCloneSeen();
      setCloneTarget(site);
    },
    [markCloneSeen],
  );
  const canDuplicate = Boolean(envkit.siteClone);
  // One minute clock for every card's relative time ("Asleep · 3 days",
  // "last opened 5 minutes ago"); paused while the window is hidden.
  const now = useMinuteNow();
  const shares = useRunningShares();
  const clockFor = (site: Site) => (site.asleep || usage?.[site.name]?.lastVisit ? now : undefined);
  const onUsageChanged = useCallback(() => setUsageKey((k) => k + 1), []);
  const onDevChanged = useCallback(() => setDevKey((k) => k + 1), []);
  const toggleCollapsed = (key: string) =>
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      writeCollapsedGroups(next);
      return next;
    });
  const UNGROUPED_KEY = '\u0000ungrouped';
  const isCollapsed = (key: string) => !filtering && collapsed.has(key);
  // New in 0.33.0-beta.50 — remove after beta.52: start/stop the dev process
  // (and Scripts in the card menu) from the Sites list. ONE dot for the page,
  // on the first visible card that has the control; gone after this visit.
  const firstCard = (has: (s: Site) => boolean) => {
    if (grouped.groups.length === 0) return grouped.ungrouped.find(has)?.name;
    for (const g of grouped.groups) {
      if (isCollapsed(g.title)) continue;
      const hit = g.sites.find(has);
      if (hit) return hit.name;
    }
    return isCollapsed(UNGROUPED_KEY) ? undefined : grouped.ungrouped.find(has)?.name;
  };
  const firstDevSite = firstCard((s) => !s.asleep && s.not_ready !== 'start' && Boolean(devStatus?.[s.name]?.dev));
  const devMarker = useSeenAfterVisit('feat-sites-dev-control', Boolean(firstDevSite));
  const devNewSite = devMarker.seen ? undefined : firstDevSite;
  // One dot for all parked projects, on the first card with Start.
  const firstParkedSite = firstCard(isParked);
  const parkedMarker = useSeenAfterVisit(PARKED_START_FEATURE, Boolean(firstParkedSite));
  const parkedNewSite = parkedMarker.seen ? undefined : firstParkedSite;
  // New in 1.0.9 (remove after 1.0.11): Open terminal on the card. One dot for
  // the page, on the first visible card with the button; gone after this visit.
  const firstTermSite = firstTerminalCard(grouped.groups, grouped.ungrouped, isCollapsed, UNGROUPED_KEY);
  const termMarker = useSeenAfterVisit('feat-sites-card-terminal', Boolean(firstTermSite));
  const termNewSite = termMarker.seen ? undefined : firstTermSite;
  const menuExtras = useSiteMenuExtras();

  const renameValid = isValidSiteGroup(renameDraft);
  const renameTitle = renameValid ? normalizeSiteGroup(renameDraft) : null;
  const submitRename = () => {
    if (!renameFrom || !renameTitle || renaming) return;
    const from = renameFrom;
    const to = renameTitle;
    setRenaming(true);
    void runAction({
      key: `rename-group-${from}`,
      label: t('sites.groups.rename'),
      startToast: false,
      successMessage: t('sites.groups.renamed'),
      run: async () => {
        await envkit.sitesActions.renameGroup(from, to);
        await refresh();
        // Carry the collapsed state over to the new title.
        setCollapsed((prev) => {
          if (!prev.has(from)) return prev;
          const next = new Set(prev);
          next.delete(from);
          next.add(to);
          writeCollapsedGroups(next);
          return next;
        });
        setRenameFrom(null);
      },
    }).finally(() => setRenaming(false));
  };
  const ungroupAll = (title: string) => setUngroupTarget(title);
  const confirmUngroupAll = (title: string) => {
    void runAction({
      key: `ungroup-${title}`,
      label: t('sites.groups.ungroupAll'),
      startToast: false,
      successMessage: t('sites.groups.ungroupedAll'),
      run: async () => {
        await envkit.sitesActions.renameGroup(title, null);
        await refresh();
      },
    });
  };
  const groupMenu = (title: string) => (
    <OverflowMenu
      label={t('sites.groups.actions')}
      items={[
        {
          id: 'rename',
          label: t('sites.groups.rename'),
          icon: 'edit',
          onSelect: () => {
            setRenameDraft(title);
            setRenameFrom(title);
          },
        },
        {
          id: 'ungroup',
          label: t('sites.groups.ungroupAll'),
          icon: 'clear',
          danger: true,
          onSelect: () => ungroupAll(title),
        },
      ]}
    />
  );
  // Technologies present across the user's sites (for the filter dropdown).
  const techOptions = useMemo(
    () =>
      [...new Set(sites.map(techKey))].sort((a, b) =>
        techLabel(a, sites, t).localeCompare(techLabel(b, sites, t)),
      ),
    [sites, t],
  );

  // One shared filter control (components/ui/FilterMenu.tsx, also on Services).
  const filterFeature = useSeenFeature('feat-filter-menu');
  const filterSections = useMemo<FilterSection[]>(
    () => [
      {
        id: 'technology',
        label: t('filters.technology'),
        value: tech,
        allValue: '',
        options: [
          { value: '', label: t('filters.allTech'), count: sites.length },
          ...techOptions.map((f) => ({ value: f, label: techLabel(f, sites, t), count: sites.filter((s) => techKey(s) === f).length })),
        ],
        onChange: setTech,
      },
    ],
    [sites, t, tech, techOptions],
  );

  const pickLinkDir = () =>
    runAction({
      key: 'pick-link-dir',
      label: t('sites.action.chooseFolder'),
      successToast: false,
      run: async () => {
        const path = await envkit.dialog.pickDirectory();
        if (!path) return;
        setLinkSource(path);
        setLinkOpen(true);
      },
    });

  // Arriving from the Dashboard's empty state ("New project" / "Add existing"):
  // act once, then clear the state so Back/Forward can't re-open a native picker.
  const intent = (location.state as { intent?: SitesIntent } | null)?.intent;
  useEffect(() => {
    if (!intent) return;
    navigate(location.pathname, { replace: true, state: null });
    if (intent === 'new') setNewMenuOpen(true);
    else if (intent === 'link') void pickLinkDir();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [intent]);

  /**
   * Enter the in-progress state of a create dialog: a fresh operation id, the
   * live progress line (silenced once Cancel is pressed). Returns the id and
   * the cleanup to run when the create settles.
   */
  const beginCreate = (): {
    opId: string;
    done: () => void;
    feed: (set: (line: string) => void) => () => void;
  } => {
    const opId = crypto.randomUUID();
    createOpId.current = opId;
    cancellingRef.current = false;
    setCancelling(false);
    setCreating(true);
    setCreateMsg(t('sites.startingProgress'));
    const off = envkit.site.onCreateProgress((p) => {
      if (!cancellingRef.current) setCreateMsg(p.message);
    });
    return {
      opId,
      // The same progress line, for the background toast once the dialog is closed.
      feed: (set) =>
        envkit.site.onCreateProgress((p) => {
          if (!cancellingRef.current) set(p.message);
        }),
      done: () => {
        off();
        createOpId.current = null;
        cancellingRef.current = false;
        setCancelling(false);
        setCreating(false);
      },
    };
  };

  /** Explicit Cancel in a create dialog. A create that already finished just completes. */
  const cancelCreate = () => {
    const opId = createOpId.current;
    if (!opId || cancellingRef.current) return;
    cancellingRef.current = true;
    setCancelling(true);
    setCreateMsg(t('sites.cancellingProgress'));
    const resume = () => {
      if (createOpId.current !== opId) return;
      cancellingRef.current = false;
      setCancelling(false);
    };
    envkit.sitesActions
      .cancelCreate(opId)
      .then((accepted) => {
        if (!accepted) resume();
      })
      .catch(resume);
  };

  /** The create resolved as cancelled: say so (and what could not be undone). */
  const toastCreateCancelled = (cleanupErrors: string[]) => {
    toast.info(
      cleanupErrors.length > 0
        ? t('sites.createCancelledLeftovers', { detail: cleanupErrors.join(' ') })
        : t('sites.createCancelled'),
    );
  };

  const submitLaravel = (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const name = String(new FormData(e.currentTarget).get('name') ?? '');
    const err = validateSiteName(name);
    if (err) {
      setLaravelErr(err);
      return;
    }
    let starterKit: string | undefined;
    if (laravelKit === 'custom') {
      const kitErr = validateStarterKit(laravelKitCustom);
      if (kitErr) {
        setLaravelErr(kitErr);
        return;
      }
      starterKit = laravelKitCustom.trim();
    } else {
      starterKit =
        LARAVEL_KIT_OPTIONS.find((o) => o.id === laravelKit)?.pkg ?? undefined;
    }
    setLaravelErr(null);
    const { opId, done, feed } = beginCreate();
    void runAction({
      detailFeed: feed,
      key: 'site-laravel',
      label: t('sites.newLaravel'),
      global: true,
      successToast: false,
      run: async () => {
        try {
          const res = await envkit.sitesActions.createLaravel(
            name,
            starterKit,
            createTargetDir || undefined,
            opId,
          );
          await refresh();
          setLaravelOpen(false);
          if (res.cancelled) {
            toastCreateCancelled(res.cleanupErrors);
            return;
          }
          navigate('/sites');
          toast.success(t('sites.action.laravelCompleted'));
          // Kits ship a JS frontend that composer does NOT install (verified:
          // node_modules is absent after create-project) — tell the user.
          if (starterKit) toast.success(t('sites.starterKitNpmHint'));
        } finally {
          done();
        }
      },
    });
  };

  const submitWordpress = (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const data = new FormData(e.currentTarget);
    const name = String(data.get('name') ?? '').trim();
    const dbName = String(data.get('dbName') ?? '').trim();
    const tablePrefix = String(data.get('tablePrefix') ?? '').trim();
    const admin = readWordPressAdminForm(data);
    const err =
      validateSiteName(name) ||
      validateDbName(dbName) ||
      validateTablePrefix(tablePrefix) ||
      (wpAuto ? validateWordPressAdmin(admin) : null);
    if (err) {
      setWpErr(err);
      return;
    }
    setWpErr(null);
    const { opId, done, feed } = beginCreate();
    void runAction({
      detailFeed: feed,
      key: 'site-wordpress',
      label: t('sites.newWordpress'),
      global: true,
      successToast: false,
      run: async () => {
        try {
          setWpErr(null);
          const res = await envkit.sitesActions.createWordPress(
            name,
            {
              dbName: dbName || undefined,
              admin: wpAuto ? admin : null,
              version: wpVersionsApi ? wordPressVersionParam(wpVersionChoice) : undefined,
              tablePrefix: wpVersionsApi ? tablePrefix || undefined : undefined,
            },
            createTargetDir || undefined,
            opId,
          );
          await refresh();
          setWpOpen(false);
          if (res.cancelled) {
            toastCreateCancelled(res.cleanupErrors);
            return;
          }
          setWpName('');
          setWpVersion(WP_VERSION_PINNED);
          navigate('/sites');
          // The files + database are always ready; the toast says how far the
          // install itself got (result.outcome) and where to go next.
          toastWordPressOutcome(res.wordpress);
        } catch (err) {
          // A refused input (bad database name, folder in use…) is shown in the dialog with the
          // fields kept, not as a "team notified" toast; anything else still reaches the toast.
          const msg = err instanceof Error ? err.message : String(err);
          if (isInputRefusal(msg) && wpOpenRef.current) {
            setWpErr(prettifyError(err));
            return;
          }
          throw err;
        } finally {
          done();
        }
      },
    });
  };

  const submitCodeIgniter = (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const name = String(new FormData(e.currentTarget).get('name') ?? '').trim();
    const err = validateSiteName(name);
    if (err) {
      setCiErr(err);
      return;
    }
    setCiErr(null);
    const { opId, done, feed } = beginCreate();
    void runAction({
      detailFeed: feed,
      key: 'site-codeigniter',
      label: t('sites.newCodeigniter'),
      global: true,
      successToast: false,
      run: async () => {
        try {
          const res = await envkit.sitesActions.createCodeIgniter(
            name,
            createTargetDir || undefined,
            opId,
          );
          await refresh();
          setCiOpen(false);
          if (res.cancelled) {
            toastCreateCancelled(res.cleanupErrors);
            return;
          }
          navigate('/sites');
          const ci = res.codeigniter;
          if (!ci.prepare) {
            toast.error(t('sites.codeigniterPrepareFailed', { error: ci.prepareError ?? '' }), { reported: false });
          } else if (!ci.prepare.dbCreated) {
            toast.error(t('siteDetail.env.ciDbFailed', { error: ci.prepare.dbError ?? '' }), { reported: false });
          } else {
            toast.success(t('sites.codeigniterReady', { url: ci.url }));
          }
        } finally {
          done();
        }
      },
    });
  };

  const submitBedrock = (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const name = String(new FormData(e.currentTarget).get('name') ?? '').trim();
    const err = validateSiteName(name);
    if (err) {
      setBrErr(err);
      return;
    }
    setBrErr(null);
    const { opId, done, feed } = beginCreate();
    void runAction({
      detailFeed: feed,
      key: 'site-bedrock',
      label: t('sites.newBedrock'),
      global: true,
      successToast: false,
      run: async () => {
        try {
          const res = await envkit.sitesActions.createBedrock(name, createTargetDir || undefined, opId);
          await refresh();
          setBrOpen(false);
          if (res.cancelled) {
            toastCreateCancelled(res.cleanupErrors);
            return;
          }
          navigate('/sites');
          const br = res.bedrock;
          if (!br.prepare) {
            toast.error(t('sites.bedrockPrepareFailed', { error: br.prepareError ?? '' }), { reported: false });
          } else if (!br.prepare.dbCreated) {
            toast.error(t('siteDetail.env.brDbFailed', { error: br.prepare.dbError ?? '' }), { reported: false });
          } else if (!br.prepare.envCreated && br.prepare.suggestions.length) {
            toast.success(t('sites.bedrockEnvKept', { url: br.url }));
          } else {
            toast.success(t('sites.bedrockReady', { url: br.url }));
          }
        } finally {
          done();
        }
      },
    });
  };

  const submitHyde = (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const create = envkit.sitesActions.createHyde;
    if (!create) return;
    const name = String(new FormData(e.currentTarget).get('name') ?? '').trim();
    const err = validateSiteName(name);
    if (err) {
      setHydeErr(err);
      return;
    }
    setHydeErr(null);
    const { opId, done, feed } = beginCreate();
    void runAction({
      detailFeed: feed,
      key: 'site-hyde',
      label: t('sites.hyde.new'),
      global: true,
      successToast: false,
      run: async () => {
        try {
          const res = await create(name, createTargetDir || undefined, opId);
          await refresh();
          setHydeOpen(false);
          if (res.cancelled) {
            toastCreateCancelled(res.cleanupErrors);
            return;
          }
          navigate(`/sites/${encodeURIComponent(res.hyde.name)}`);
          toast.success(t('sites.hyde.ready', { url: res.hyde.url }));
        } finally {
          done();
        }
      },
    });
  };

  const submitForum = (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const kind = forumKind;
    const create = kind === 'flarum' ? envkit.sitesActions.createFlarum : envkit.sitesActions.createPhpbb;
    if (!kind || !create) return;
    const data = new FormData(e.currentTarget);
    const field = (k: string) => String(data.get(k) ?? '').trim();
    const name = field('name');
    const admin = { title: field('title') || undefined, user: field('adminUser'), password: String(data.get('adminPassword') ?? ''), email: field('adminEmail') };
    const err =
      validateSiteName(name) ||
      (!admin.user || !admin.password || !admin.email ? t('sites.forum.adminRequired') : null) ||
      (admin.password.length < 8 ? t('sites.forum.passwordShort') : null);
    setForumDraft({ kind, name, title: field('title'), user: admin.user, password: admin.password, email: admin.email });
    if (err) {
      setForumErr(err);
      // The same message again doesn't re-run the effect: bring it back into view here.
      if (err === forumErr) forumErrRef.current?.scrollIntoView({ block: 'nearest' });
      return;
    }
    setForumErr(null);
    const label = kind === 'flarum' ? t('sites.forum.newFlarum') : t('sites.forum.newPhpbb');
    const { opId, done, feed } = beginCreate();
    void runAction({
      detailFeed: feed,
      key: `site-${kind}`,
      label,
      global: true,
      successToast: false,
      // A failure shows in the form, which keeps what was typed (no toast left over the dialog).
      errorToast: false,
      run: async () => {
        try {
          let res: Awaited<ReturnType<typeof create>>;
          try {
            res = await create(name, admin, createTargetDir || undefined, opId);
          } catch (e) {
            setForumErr(prettifyError(e));
            throw e;
          }
          await refresh();
          setForumKind(null);
          setForumDraft(null);
          if (res.cancelled) {
            toastCreateCancelled(res.cleanupErrors);
            return;
          }
          navigate('/sites');
          const forum: ForumCreateResult = res.forum;
          toast.success(t('sites.forum.ready', { url: forum.url, user: forum.adminUser }));
        } finally {
          done();
        }
      },
    });
  };

  const submitBlueprint = (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const data = new FormData(e.currentTarget);
    const name = String(data.get('name') ?? '').trim();
    const dbName = String(data.get('dbName') ?? '').trim();
    const selectedId = String(data.get('blueprintId') ?? bpId).trim();
    // Only a dump-less WordPress blueprint takes a prefix (a dump brings its own), Rust app only.
    const tablePrefix = bpOffersWordPress && wpVersionsApi ? String(data.get('tablePrefix') ?? '').trim() : '';
    const installWordPress = bpOffersWordPress && bpAuto;
    const admin = readWordPressAdminForm(data);
    const err =
      validateSiteName(name) ||
      validateDbName(dbName) ||
      validateTablePrefix(tablePrefix) ||
      (installWordPress ? validateWordPressAdmin(admin) : null);
    if (!selectedId) {
      setBpErr(t('sites.blueprintNoBlueprints'));
      return;
    }
    if (err) {
      setBpErr(err);
      return;
    }
    setBpErr(null);
    const { opId, done, feed } = beginCreate();
    void runAction({
      detailFeed: feed,
      key: 'site-blueprint',
      label: t('sites.action.fromBlueprint'),
      global: true,
      successToast: false,
      run: async () => {
        try {
          const res = await envkit.blueprints.createSite(
            selectedId,
            {
              name,
              dbName: dbName || undefined,
              admin: installWordPress ? admin : null,
              tablePrefix: tablePrefix || undefined,
            },
            opId,
          );
          await refresh();
          setBpOpen(false);
          if (res.cancelled) {
            toastCreateCancelled(res.cleanupErrors);
            return;
          }
          setBpName('');
          navigate('/sites');
          const notes = (res.blueprint.notes?.filter(Boolean) ?? []).join('; ');
          if (res.blueprint.wordpress) {
            toastWordPressOutcome(res.blueprint.wordpress, notes);
          } else {
            const ready = t('sites.blueprintReady', { url: res.blueprint.url });
            toast.success(notes ? `${ready} — ${notes}` : ready);
          }
        } finally {
          done();
        }
      },
    });
  };

  const submitNode = (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const name = String(new FormData(e.currentTarget).get('name') ?? '');
    const err = validateSiteName(name);
    if (err) {
      setNodeErr(err);
      return;
    }
    setNodeErr(null);
    const { opId, done, feed } = beginCreate();
    void runAction({
      detailFeed: feed,
      key: 'site-node',
      label: t('sites.newNode'),
      global: true,
      successToast: false,
      run: async () => {
        try {
          const res = await envkit.sitesActions.createNode(
            name,
            nodeFramework,
            createTargetDir || undefined,
            opId,
          );
          await refresh();
          setNodeOpen(false);
          if (res.cancelled) {
            toastCreateCancelled(res.cleanupErrors);
            return;
          }
          navigate('/sites');
          toast.success(t('sites.action.nodeCompleted'));
        } finally {
          done();
        }
      },
    });
  };

  const submitEmpty = (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const name = String(new FormData(e.currentTarget).get('name') ?? '');
    const err = validateSiteName(name);
    if (err) {
      setEmptyErr(err);
      return;
    }
    setEmptyErr(null);
    void runAction({
      key: 'site-empty',
      label: t('sites.action.newEmpty'),
      global: true,
      run: async () => {
        await envkit.sitesActions.createEmpty(name.trim());
        await refresh();
        setEmptyOpen(false);
        navigate('/sites');
      },
    });
  };

  const submitProxy = (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const data = new FormData(e.currentTarget);
    const name = String(data.get('name') ?? '');
    const portRaw = String(data.get('port') ?? '').trim();
    const domain = String(data.get('domain') ?? '').trim();
    const err = validateSiteName(name);
    if (err) {
      setProxyErr(err);
      return;
    }
    const port = Number(portRaw);
    if (!Number.isInteger(port) || port < 1 || port > 65535) {
      setProxyErr(t('sites.proxyPortInvalid'));
      return;
    }
    setProxyErr(null);
    void runAction({
      key: 'site-proxy',
      label: t('sites.action.newProxy'),
      global: true,
      run: async () => {
        await envkit.sitesActions.createProxy(name.trim(), port, domain || undefined);
        await refresh();
        setProxyOpen(false);
        navigate('/sites');
      },
    });
  };

  /**
   * After Add existing / Clone: a project that waits for its first step opens on its page, with
   * the Prepare plan already showing (#268; nothing runs until it is confirmed). A new Laravel site opens on its page, where Prepare Laravel
   * offers composer install, .env, key, database and migrate (Rust app).
   */
  const openIfNewLaravel = (list: unknown, before: Set<string>): boolean => {
    if (!envkit.sitesActions.laravelPreparePlan || !Array.isArray(list)) return false;
    // A Laravel for Rust app too: its page's Prepare builds it and starts `laravel dev`.
    const added = (list as Site[]).find(
      (x) => !before.has(x.name) && (x.framework === 'laravel' || (x.framework === 'laravel-rust' && !!envkit.sitesActions.laravelRustPreparePlan) ||
          (x.framework === 'laravel-go' && !!envkit.sitesActions.laravelGoPreparePlan) ||
          (x.framework === 'hyde' && !!envkit.sitesActions.prepareHyde)),
    );
    if (!added) return false;
    navigate(`/sites/${encodeURIComponent(added.name)}`, added.not_ready ? { state: { prepare: true } } : undefined);
    return true;
  };

  const submitLink = (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (!linkSource || linking) return;
    const name = String(new FormData(e.currentTarget).get('name') ?? '').trim();
    setLinking(true);
    void runAction({
      key: 'site-link',
      label: t('sites.action.linkProject'),
      global: true,
      run: async () => {
        const before = new Set(allSites.map((x) => x.name));
        const res = await envkit.sitesActions.linkExisting(linkSource, name || undefined);
        setLinkOpen(false);
        setLinkSource(null);
        await refresh();
        if (!openIfNewLaravel(res.sites, before)) navigate('/sites');
      },
    }).finally(() => setLinking(false));
  };

  const submitClone = (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const data = new FormData(e.currentTarget);
    const url = String(data.get('url') ?? '').trim();
    const name = String(data.get('name') ?? '').trim();
    const err = validateGitUrl(url) || (name ? validateSiteName(name) : null);
    if (err) {
      setCloneErr(err);
      return;
    }
    setCloneErr(null);
    void runAction({
      key: 'site-clone',
      label: t('sites.cloneGit'),
      global: true,
      errorToast: false,
      run: async () => {
        const before = new Set(allSites.map((x) => x.name));
        // The dialog stays until the clone worked: after a mistyped address its fields are still
        // there, with the reason under them. Closed meanwhile, the reason comes as a toast.
        const res = await envkit.sitesActions
          .cloneGit(url, name || undefined, createTargetDir || undefined)
          .catch((err: unknown) => {
            if (cloneOpenRef.current) setCloneErr(prettifyError(err));
            else toast.error(`${t('sites.cloneGit')}: ${prettifyError(err)}`);
            throw err;
          });
        setCloneOpen(false);
        await refresh();
        // What the clone left for the user to run once they trust the repo (#265): the repo's
        // Composer scripts, a Node dev server that was set up but not started.
        const notes = (res as { notes?: { code?: string; message?: string }[] } | undefined)?.notes ?? [];
        for (const n of notes) {
          if (n?.message) toast.info(t(`sites.cloneNotes.${n.code ?? ''}`, { defaultValue: n.message }));
        }
        if (!openIfNewLaravel((res as { sites?: unknown } | undefined)?.sites, before)) navigate('/sites');
      },
    });
  };

  // Sites → New project: every project type the picker offers, each opening its own create dialog.
  // Platform/app conditions (Laravel for Rust/Go only where the bridge has them) stay here.
  const newProjectChoices: NewProjectChoice[] = [
    {
      id: 'laravel' as const,
      label: t('sites.newLaravel'),
      desc: t('sites.newMenu.laravelDesc'),
      logo: 'laravel' as const,
      lang: 'php' as const,
      isNew: !!envkit.sitesActions.createLaravelApp && !laravelOneClickSeen.seen,
      run: () => {
        void loadProjectRoots();
        laravelOneClickSeen.markSeen();
        setLaravelOpen(true);
      },
    },
    // Laravel for Rust (beta, Rust app only); NEW until opened once.
    ...(envkit.sitesActions.createLaravelRust
      ? [
          {
            id: 'laravelRust' as const,
            label: t('laravelRust.menuLabel'),
            desc: t('laravelRust.menuDesc'),
            logo: 'laravel' as const,
            lang: 'rust' as const,
            isNew: !laravelRustSeen.seen,
            beta: true,
            run: () => {
              void loadProjectRoots();
              laravelRustSeen.markSeen();
              setLaravelRustOpen(true);
            },
          },
        ]
      : []),
    // Laravel for Go (beta, Rust app only); NEW until opened once.
    ...(envkit.sitesActions.createLaravelGo
      ? [
          {
            id: 'laravelGo' as const,
            label: t('laravelGo.menuLabel'),
            desc: t('laravelGo.menuDesc'),
            logo: 'laravel' as const,
            lang: 'go' as const,
            isNew: !laravelGoSeen.seen,
            beta: true,
            run: () => {
              void loadProjectRoots();
              laravelGoSeen.markSeen();
              setLaravelGoOpen(true);
            },
          },
        ]
      : []),
    {
      id: 'wordpress' as const,
      label: t('sites.newWordpress'),
      desc: t('sites.newMenu.wordpressDesc'),
      logo: 'wordpress' as const,
      run: () => {
        void loadProjectRoots();
        setWpOpen(true);
      },
    },
    {
      id: 'codeigniter' as const,
      label: t('sites.newCodeigniter'),
      desc: t('sites.newMenu.codeigniterDesc'),
      logo: 'codeigniter' as const,
      run: () => {
        void loadProjectRoots();
        setCiErr(null);
        setCiOpen(true);
      },
    },
    {
      id: 'bedrock' as const,
      label: t('sites.newBedrock'),
      desc: t('sites.newMenu.bedrockDesc'),
      logo: 'wordpress' as const,
      run: () => {
        void loadProjectRoots();
        setBrErr(null);
        setBrOpen(true);
      },
    },
    // HydePHP (#269, Rust app only).
    ...(envkit.sitesActions.createHyde
      ? [
          {
            id: 'hyde' as const,
            label: 'HydePHP',
            desc: t('sites.hyde.desc'),
            logo: 'hyde' as const,
            isNew: !hydeSeen.seen,
            run: () => {
              void loadProjectRoots();
              hydeSeen.markSeen();
              setHydeErr(null);
              setHydeOpen(true);
            },
          },
        ]
      : []),
    // Forums (#233, Rust app only).
    ...(envkit.sitesActions.createFlarum && envkit.sitesActions.createPhpbb
      ? (['flarum', 'phpbb'] as const).map((kind) => ({
          id: kind,
          label: kind === 'flarum' ? 'Flarum' : 'phpBB',
          desc: t(kind === 'flarum' ? 'sites.forum.flarumDesc' : 'sites.forum.phpbbDesc'),
          logo: kind,
          isNew: !forumsSeen.seen,
          run: () => {
            void loadProjectRoots();
            forumsSeen.markSeen();
            setForumErr(null);
            setForumDraft((d) => (d?.kind === kind ? d : null));
            setForumKind(kind);
          },
        }))
      : []),
    {
      id: 'blueprint' as const,
      label: t('sites.newFromBlueprint'),
      desc: t('sites.newMenu.blueprintDesc'),
      logo: 'generic' as const,
      run: () => {
        void (async () => {
          const list = await envkit.blueprints.list();
          setBpList(list);
          setBpId(list[0]?.id ?? '');
          setBpAuto(true);
          setBpErr(list.length ? null : t('sites.blueprintNoBlueprints'));
          setBpOpen(true);
        })();
      },
    },
    {
      id: 'node' as const,
      label: t('sites.newNode'),
      desc: t('sites.newMenu.nodeDesc'),
      logo: 'node' as const,
      run: () => {
        void loadProjectRoots();
        setNodeOpen(true);
      },
    },
    {
      id: 'empty' as const,
      label: t('sites.newEmpty'),
      desc: t('sites.newMenu.emptyDesc'),
      logo: 'generic' as const,
      run: () => setEmptyOpen(true),
    },
    {
      id: 'proxy' as const,
      label: t('sites.newProxy'),
      desc: t('sites.newMenu.proxyDesc'),
      logo: 'proxy' as const,
      run: () => setProxyOpen(true),
    },
  ];

  return (
    <div ref={scrollRef} className="flex flex-col gap-5">
      {/* One row: the New project button (it opens the project-type picker
          dialog, NewProjectPicker), the other
          actions in an ActionBar that folds instead of wrapping, filters last.
          Pinned while the list scrolls. Sticky stops at <main>'s padding edge,
          so the negative top (= that padding) pins it flush to the pane's top
          and the negative margins stretch the band over the padding. The fill
          is transparent until data-stuck, so cards never show through the
          buttons and the band is invisible at rest. */}
      <div
        ref={stickyRef}
        data-stuck={stuck ? '' : undefined}
        className="app-sticky sticky -top-5 z-[var(--z-sticky)] -mx-4 -my-3 flex items-center gap-2 px-4 py-3 sm:-top-6 sm:-mx-6 sm:px-6"
      >
        <div className="relative shrink-0">
          <Button
            variant="primary"
            size="sm"
            onClick={() => {
              newPickerFeature.markSeen();
              setNewMenuOpen(true);
            }}
            aria-haspopup="dialog"
          >
            <Icon name="plus" size={15} className="-ms-0.5" />
            {t('sites.newProject')}
          </Button>
          {!newPickerFeature.seen && <NewDot className="pointer-events-none absolute -end-0.5 -top-0.5 z-10" title={t('nav.newFeature')} />}
          <NewProjectPicker
            open={newMenuOpen}
            onClose={() => setNewMenuOpen(false)}
            choices={newProjectChoices}
          />
        </div>
        <ActionBar
          label={t('nav.sites')}
          items={[
            {
              id: 'add-existing',
              label: t('sites.addExisting'),
              icon: 'folder',
              priority: 20,
              onSelect: () => void pickLinkDir(),
            },
            {
              id: 'clone-git',
              label: t('sites.cloneGit'),
              icon: 'gitBranch',
              priority: 10,
              onSelect: () => {
                void loadProjectRoots();
                setCloneOpen(true);
              },
            },
          ]}
        />
        {/* This group gives way before the actions do (the search box shrinks first), so "Add
            existing project" and "Clone from Git" stay reachable at 900 px and nothing runs past
            the window edge. */}
        <div className="flex min-w-0 shrink items-center justify-end gap-2">
          <div className="relative flex shrink-0 items-center gap-2">
            {/* New in the Rust/Tauri build: hide/unhide and the order. One dot for the pair,
                and only when one of the two controls it announces is drawn. */}
            {(hiddenN > 0 || allSites.length > 1) && !hideSortFeature.seen && <NewDot className="pointer-events-none absolute -end-0.5 -top-0.5 z-10" title={t('nav.newFeature')} />}
            <HiddenToggle
              count={hiddenN}
              on={showHidden}
              onChange={(on) => {
                hideSortFeature.markSeen();
                setShowHidden(on);
              }}
            />
            {allSites.length > 1 && (
              <>
                <Dropdown<SiteSort>
                  controlSize="sm"
                  ariaLabel={t('sites.sort.aria')}
                  className="w-36 shrink-0 xl:w-44"
                  value={sort}
                  options={SITE_SORTS.map((s) => ({ value: s, label: t(`sites.sort.${s}`) }))}
                  onChange={pickSort}
                />
              </>
            )}
          </div>
          {techOptions.length > 1 && (
            <FilterMenu
              sections={filterSections}
              newDot={filterFeature.seen ? undefined : t('nav.newFeature')}
              onOpen={filterFeature.markSeen}
            />
          )}
          <SearchInput
            wrapperClassName="min-w-[5.5rem] max-w-40 flex-1 xl:max-w-56"
            placeholder={t('sites.searchPlaceholder')}
            aria-label={t('sites.searchAria')}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>
      </div>

      {(query.trim() || tech) && sites.length > 0 && (
        <FilterSummary
          text={t('sites.showing', { visible: visible.length, total: sites.length })}
          sections={filterSections}
          onClear={() => {
            setQuery('');
            setTech('');
          }}
          clearLabel={t('services.clearFilters')}
        />
      )}

      {allSites.length === 0 ? (
        <Empty art={<Anim name="empty" size={64} />}>{t('sites.emptyNone')}</Empty>
      ) : sites.length === 0 ? (
        <Empty
          action={
            <Button size="sm" variant="outline" onClick={() => setShowHidden(true)}>
              {t('hidden.showButton')}
            </Button>
          }
        >
          {t('sites.hide.allHidden')}
        </Empty>
      ) : visible.length === 0 ? (
        <Empty>{tech || query.trim() ? t('sites.noFilterMatch') : t('sites.noMatch', { query })}</Empty>
      ) : grouped.groups.length === 0 ? (
        <SortableGrid className={SITE_GRID} names={grouped.ungrouped.map((x) => x.name)} enabled={canDrag} onMove={moveIn(grouped.ungrouped)}>
          {grouped.ungrouped.map((site) => (
            <Fragment key={site.name}>
              <SiteCard site={site} defaultPhp={defaultPhp} onCopied={setCopied} onMove={onMove} onRemove={onRemove} onDuplicate={canDuplicate ? onDuplicate : undefined} duplicateNew={!cloneFeature.seen} sleepNew={!sleepFeature.seen} onSleepUsed={sleepFeature.markSeen} usage={usage?.[site.name]} onUsageChanged={onUsageChanged} dev={devStatus?.[site.name]} onDevChanged={onDevChanged} devNew={site.name === devNewSite} onDevUsed={devMarker.markSeen} parkedNew={site.name === parkedNewSite} onParkedUsed={parkedMarker.markSeen} terminalNew={site.name === termNewSite} onTerminalUsed={termMarker.markSeen} now={clockFor(site)} share={shares.get(site.name)} hidden={hiddenItems.sites.has(site.name)} onHide={onHide} drag={dragProp} menuExtras={menuExtras} />
            </Fragment>
          ))}
        </SortableGrid>
      ) : (
        <div className="flex flex-col gap-6">
          {grouped.groups.map((g) => (
            <SiteGroupSection
              key={g.title}
              title={g.title}
              count={g.sites.length}
              collapsed={isCollapsed(g.title)}
              onToggle={() => toggleCollapsed(g.title)}
              menu={groupMenu(g.title)}
            >
              <SortableGrid className={SITE_GRID} names={g.sites.map((x) => x.name)} enabled={canDrag} onMove={moveIn(g.sites)}>
                {g.sites.map((site) => (
                  <Fragment key={site.name}>
                    <SiteCard site={site} defaultPhp={defaultPhp} onCopied={setCopied} onMove={onMove} onRemove={onRemove} onDuplicate={canDuplicate ? onDuplicate : undefined} duplicateNew={!cloneFeature.seen} sleepNew={!sleepFeature.seen} onSleepUsed={sleepFeature.markSeen} usage={usage?.[site.name]} onUsageChanged={onUsageChanged} dev={devStatus?.[site.name]} onDevChanged={onDevChanged} devNew={site.name === devNewSite} onDevUsed={devMarker.markSeen} parkedNew={site.name === parkedNewSite} onParkedUsed={parkedMarker.markSeen} terminalNew={site.name === termNewSite} onTerminalUsed={termMarker.markSeen} now={clockFor(site)} share={shares.get(site.name)} hidden={hiddenItems.sites.has(site.name)} onHide={onHide} drag={dragProp} menuExtras={menuExtras} />
                  </Fragment>
                ))}
              </SortableGrid>
            </SiteGroupSection>
          ))}
          {grouped.ungrouped.length > 0 && (
            <SiteGroupSection
              title={null}
              count={grouped.ungrouped.length}
              collapsed={isCollapsed(UNGROUPED_KEY)}
              onToggle={() => toggleCollapsed(UNGROUPED_KEY)}
            >
              <SortableGrid className={SITE_GRID} names={grouped.ungrouped.map((x) => x.name)} enabled={canDrag} onMove={moveIn(grouped.ungrouped)}>
                {grouped.ungrouped.map((site) => (
                  <Fragment key={site.name}>
                    <SiteCard site={site} defaultPhp={defaultPhp} onCopied={setCopied} onMove={onMove} onRemove={onRemove} onDuplicate={canDuplicate ? onDuplicate : undefined} duplicateNew={!cloneFeature.seen} sleepNew={!sleepFeature.seen} onSleepUsed={sleepFeature.markSeen} usage={usage?.[site.name]} onUsageChanged={onUsageChanged} dev={devStatus?.[site.name]} onDevChanged={onDevChanged} devNew={site.name === devNewSite} onDevUsed={devMarker.markSeen} parkedNew={site.name === parkedNewSite} onParkedUsed={parkedMarker.markSeen} terminalNew={site.name === termNewSite} onTerminalUsed={termMarker.markSeen} now={clockFor(site)} share={shares.get(site.name)} hidden={hiddenItems.sites.has(site.name)} onHide={onHide} drag={dragProp} menuExtras={menuExtras} />
                  </Fragment>
                ))}
              </SortableGrid>
            </SiteGroupSection>
          )}
        </div>
      )}

      {moveTarget && (
        <SiteGroupModal
          open={moveOpen}
          onClose={() => setMoveOpen(false)}
          site={moveTarget}
          groups={allGroupTitles}
        />
      )}

      <CloneSiteModal site={cloneTarget} onClose={() => setCloneTarget(null)} onCloned={() => refresh()} />

      <RemoveSiteModal
        site={removeTarget}
        onClose={() => setRemoveTarget(null)}
        onRemoved={refresh}
      />

      <ExtensionDialogs />

      <Modal
        open={renameFrom !== null}
        onClose={() => setRenameFrom(null)}
        title={t('sites.groups.renameTitle', { title: renameFrom ?? '' })}
      >
        <form
          className="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            submitRename();
          }}
        >
          <Field label={t('sites.groups.nameLabel')}>
            <Input
              autoFocus
              value={renameDraft}
              maxLength={SITE_GROUP_MAX_LENGTH + 10}
              onChange={(e) => setRenameDraft(e.target.value)}
              aria-invalid={renameDraft.trim() !== '' && !renameValid ? true : undefined}
            />
          </Field>
          {renameDraft.trim() !== '' && !renameValid && (
            <FieldError>{t('sites.groups.invalidTitle')}</FieldError>
          )}
          <div className="flex flex-wrap justify-end gap-2">
            <Button size="sm" onClick={() => setRenameFrom(null)}>
              {t('common.cancel')}
            </Button>
            <Button
              type="submit"
              variant="primary"
              size="sm"
              busy={renaming}
              disabled={!renameTitle || renameTitle === renameFrom}
            >
              {t('common.save')}
            </Button>
          </div>
        </form>
      </Modal>

      <Modal
        open={laravelRustOpen}
        guardChanges={!creating && !flowDone}
        onClose={() => {
          if (!creating) setLaravelRustOpen(false);
        }}
        title={t('laravelRust.dialogTitle')}
        className="max-w-lg"
      >
        {laravelRustOpen && (
          <LaravelRustCreateFlow
            rootField={projectRootField}
            targetDir={createTargetDir || undefined}
            setBusy={setCreating}
            setDone={setFlowDone}
            onCreated={refresh}
            onClose={() => setLaravelRustOpen(false)}
          />
        )}
      </Modal>

      <Modal
        open={laravelGoOpen}
        guardChanges={!creating && !flowDone}
        onClose={() => {
          if (!creating) setLaravelGoOpen(false);
        }}
        title={t('laravelGo.dialogTitle')}
        className="max-w-lg"
      >
        {laravelGoOpen && (
          <LaravelRustCreateFlow
            lang="go"
            rootField={projectRootField}
            targetDir={createTargetDir || undefined}
            setBusy={setCreating}
            setDone={setFlowDone}
            onCreated={refresh}
            onClose={() => setLaravelGoOpen(false)}
          />
        )}
      </Modal>

      <Modal
        open={laravelOpen}
        guardChanges={!creating && !flowDone}
        onClose={() => {
          // Only the runAction path (no in-dialog flow) can finish in the background toast.
          if (!creating || !envkit.sitesActions.createLaravelApp) setLaravelOpen(false);
        }}
        title={t('sites.newLaravel')}
        className="max-w-lg"
      >
        {envkit.sitesActions.createLaravelApp ? (
          laravelOpen && (
            <LaravelCreateFlow
              rootField={projectRootField}
              targetDir={createTargetDir || undefined}
              setBusy={setCreating}
              setDone={setFlowDone}
              onCreated={refresh}
              onClose={() => setLaravelOpen(false)}
            />
          )
        ) : creating ? (
          <CreateProgress
            message={createMsg} note={t('sites.composerNote')}
            cancelling={cancelling}
            onCancel={cancelCreate}
          />
        ) : (
          <form onSubmit={submitLaravel} className="flex flex-col gap-4">
          <Field label={t('sites.starterKit')}>
            <LaravelKitPicker value={laravelKit} onChange={setLaravelKit} />
          </Field>
          {laravelKit === 'custom' && (
            <Field label={t('sites.starterKitCustomLabel')}>
              <Input
                value={laravelKitCustom}
                onChange={(e) => setLaravelKitCustom(e.target.value)}
                placeholder="vendor/package"
                autoComplete="off"
                spellCheck={false}
              />
            </Field>
          )}
          {laravelKit !== 'default' && (
            <p className="text-xs text-text-muted">{t('sites.starterKitNote')}</p>
          )}
          <Field label={t('sites.folderName')}>
            <Input name="name" required placeholder="my-app" autoComplete="off" />
          </Field>
          {projectRootField}
          <p className="text-xs text-text-muted">
            {t('sites.laravelCreatesNote', { dir: createDestDir })}
          </p>
          {laravelErr && <FieldError>{laravelErr}</FieldError>}
          <div className="flex flex-wrap justify-end gap-2">
            <Button type="button" onClick={() => setLaravelOpen(false)}>
              {t('common.cancel')}
            </Button>
            <Button type="submit" variant="primary">
              {t('common.create')}
            </Button>
          </div>
        </form>
        )}
      </Modal>

      <Modal
        open={wpOpen}
        // While a create runs, closing hands it to the background toast (Cancel is the only stop).
        guardChanges={!creating}
        onClose={() => setWpOpen(false)}
        title={t('sites.newWordpress')}
        className="max-w-lg"
      >
        {creating && (
          <CreateProgress
            message={createMsg} note={t('sites.wpDownloadNote')}
            cancelling={cancelling}
            onCancel={cancelCreate}
          />
        )}
        {(
          <form onSubmit={submitWordpress} className={creating ? 'hidden' : 'flex flex-col gap-4'}>
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <Field label={t('sites.folderName')}>
                <Input
                  name="name"
                  required
                  placeholder="my-blog"
                  autoComplete="off"
                  spellCheck={false}
                  value={wpName}
                  onChange={(e) => setWpName(e.target.value)}
                />
              </Field>
              <Field label={t('sites.wpDbName')}>
                <Input
                  name="dbName"
                  placeholder={sanitizeDbName(wpName || 'my-blog')}
                  autoComplete="off"
                  spellCheck={false}
                />
              </Field>
            </div>
            <p className="-mt-2 text-xs text-text-muted">{t('sites.wpDbNameHint')}</p>
            {wpVersionsApi && (
              <div className="flex flex-col gap-1.5 text-sm">
                <span className="flex items-center gap-1.5 font-medium text-foreground">
                  {t('sites.wpVersion')}
                  {!wpVersionFeature.seen && <NewDot title={t('nav.newFeature')} />}
                </span>
                {/* Opening or focusing the picker counts as seeing it. */}
                <div onPointerDownCapture={wpVersionFeature.markSeen} onFocusCapture={wpVersionFeature.markSeen}>
                  <Dropdown
                    value={wpVersionChoice}
                    onChange={setWpVersion}
                    ariaLabel={t('sites.wpVersion')}
                    dir="ltr"
                    options={wpVersionOptions}
                  />
                </div>
                <Hint className="text-xs">
                  {wpVersions && !wpVersions.latest
                    ? t('sites.wpVersionOffline')
                    : wpVersionChoice === WP_VERSION_PINNED
                      ? t('sites.wpVersionHintPinned')
                      : t('sites.wpVersionHintOther')}
                </Hint>
              </div>
            )}
            {wpVersionsApi && (
              <div className="flex flex-col gap-1.5 text-sm">
                <label htmlFor="wp-table-prefix" className="flex items-center gap-1.5 font-medium text-foreground">
                  {t('sites.wpTablePrefix')}
                  {!wpPrefixFeature.seen && <NewDot title={t('nav.newFeature')} />}
                </label>
                <Input
                  id="wp-table-prefix"
                  name="tablePrefix"
                  placeholder="wp_"
                  autoComplete="off"
                  spellCheck={false}
                  dir="ltr"
                  maxLength={32}
                  onFocus={wpPrefixFeature.markSeen}
                />
                <Hint className="text-xs">{t('sites.wpTablePrefixHint')}</Hint>
              </div>
            )}
            <WordPressAdminFields enabled={wpAuto} onToggle={setWpAuto} />
            {projectRootField}
            <p className="text-xs text-text-muted">
              {t('sites.wordpressCreatesNote', {
                version: wordPressVersionShown(wpVersionChoice, wpPinned, wpVersions),
                dir: createDestDir,
              })}
            </p>
            {wpErr && <FieldError>{wpErr}</FieldError>}
            <div className="flex flex-wrap justify-end gap-2">
              <Button type="button" onClick={() => setWpOpen(false)}>
                {t('common.cancel')}
              </Button>
              <Button type="submit" variant="primary">
                {t('common.create')}
              </Button>
            </div>
          </form>
        )}
      </Modal>

      <Modal
        open={ciOpen}
        // While a create runs, closing hands it to the background toast (Cancel is the only stop).
        guardChanges={!creating}
        onClose={() => setCiOpen(false)}
        title={t('sites.newCodeigniter')}
        className="max-w-lg"
      >
        {creating ? (
          <CreateProgress message={createMsg} cancelling={cancelling} onCancel={cancelCreate} />
        ) : (
          <form onSubmit={submitCodeIgniter} className="flex flex-col gap-4">
            <Field label={t('sites.folderName')}>
              <Input name="name" required placeholder="my-app" autoComplete="off" spellCheck={false} />
            </Field>
            {projectRootField}
            <p className="text-xs text-text-muted">{t('sites.codeigniterCreatesNote', { dir: createDestDir })}</p>
            {ciErr && <FieldError>{ciErr}</FieldError>}
            <div className="flex flex-wrap justify-end gap-2">
              <Button type="button" onClick={() => setCiOpen(false)}>
                {t('common.cancel')}
              </Button>
              <Button type="submit" variant="primary">
                {t('common.create')}
              </Button>
            </div>
          </form>
        )}
      </Modal>

      <Modal
        open={brOpen}
        // While a create runs, closing hands it to the background toast (Cancel is the only stop).
        guardChanges={!creating}
        onClose={() => setBrOpen(false)}
        title={t('sites.newBedrock')}
        className="max-w-lg"
      >
        {creating ? (
          <CreateProgress message={createMsg} cancelling={cancelling} onCancel={cancelCreate} />
        ) : (
          <form onSubmit={submitBedrock} className="flex flex-col gap-4">
            <Field label={t('sites.folderName')}>
              <Input name="name" required placeholder="my-site" autoComplete="off" spellCheck={false} />
            </Field>
            {projectRootField}
            <p className="text-xs text-text-muted">{t('sites.bedrockCreatesNote', { dir: createDestDir })}</p>
            {brErr && <FieldError>{brErr}</FieldError>}
            <div className="flex flex-wrap justify-end gap-2">
              <Button type="button" onClick={() => setBrOpen(false)}>
                {t('common.cancel')}
              </Button>
              <Button type="submit" variant="primary">
                {t('common.create')}
              </Button>
            </div>
          </form>
        )}
      </Modal>

      <Modal
        open={hydeOpen}
        // While a create runs, closing hands it to the background toast (Cancel is the only stop).
        guardChanges={!creating}
        onClose={() => setHydeOpen(false)}
        title={t('sites.hyde.new')}
        className="max-w-lg"
      >
        {creating ? (
          <CreateProgress message={createMsg} cancelling={cancelling} onCancel={cancelCreate} />
        ) : (
          <form onSubmit={submitHyde} className="flex flex-col gap-4">
            <Field label={t('sites.folderName')}>
              <Input name="name" required placeholder="my-docs" autoComplete="off" spellCheck={false} />
            </Field>
            {projectRootField}
            <p className="text-xs text-text-muted">{t('sites.hyde.createsNote', { dir: createDestDir })}</p>
            {hydeErr && <FieldError>{hydeErr}</FieldError>}
            <div className="flex flex-wrap justify-end gap-2">
              <Button type="button" onClick={() => setHydeOpen(false)}>
                {t('common.cancel')}
              </Button>
              <Button type="submit" variant="primary">
                {t('common.create')}
              </Button>
            </div>
          </form>
        )}
      </Modal>

      <Modal
        open={forumKind !== null}
        // While a create runs, closing hands it to the background toast (Cancel is the only stop).
        guardChanges={!creating}
        onClose={() => setForumKind(null)}
        title={forumKind === 'phpbb' ? t('sites.forum.newPhpbb') : t('sites.forum.newFlarum')}
        className="max-w-lg"
      >
        {creating ? (
          <CreateProgress message={createMsg} cancelling={cancelling} onCancel={cancelCreate} />
        ) : (
          <form onSubmit={submitForum} className="flex flex-col gap-4">
            <Field label={t('sites.folderName')}>
              <Input name="name" required defaultValue={forumDraft?.name} placeholder={forumKind === 'phpbb' ? 'board' : 'forum'} autoComplete="off" spellCheck={false} />
            </Field>
            {projectRootFieldWith(forumKind === 'phpbb' ? t('sites.forum.phpbbRootHint') : t('sites.forum.flarumRootHint'))}
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <Field label={t('sites.forum.title')}>
                <Input name="title" defaultValue={forumDraft?.title} placeholder={t('sites.forum.titlePlaceholder')} autoComplete="off" />
              </Field>
              <Field label={t('sites.wpAdminUser')}>
                <Input name="adminUser" required defaultValue={forumDraft?.user ?? 'admin'} autoComplete="off" spellCheck={false} />
              </Field>
              <Field label={t('sites.wpAdminPassword')}>
                <PasswordInput name="adminPassword" required minLength={8} defaultValue={forumDraft?.password} autoComplete="new-password" />
              </Field>
              <Field label={t('sites.wpAdminEmail')}>
                <Input name="adminEmail" type="email" required defaultValue={forumDraft?.email} placeholder="you@example.com" autoComplete="off" spellCheck={false} />
              </Field>
            </div>
            <p className="text-xs text-text-muted">
              {forumKind === 'phpbb'
                ? t('sites.forum.phpbbCreatesNote', { dir: createDestDir })
                : t('sites.forum.flarumCreatesNote', { dir: createDestDir })}
            </p>
            {forumErr && (
              <div ref={forumErrRef} className="scroll-mb-16">
                <FieldError className="max-h-40 overflow-y-auto whitespace-pre-wrap break-words">{forumErr}</FieldError>
              </div>
            )}
            <div className="flex flex-wrap justify-end gap-2">
              <Button type="button" onClick={() => setForumKind(null)}>
                {t('common.cancel')}
              </Button>
              <Button type="submit" variant="primary">
                {t('common.create')}
              </Button>
            </div>
          </form>
        )}
      </Modal>

      <Modal
        open={bpOpen}
        // While a create runs, closing hands it to the background toast (Cancel is the only stop).
        guardChanges={!creating}
        onClose={() => setBpOpen(false)}
        title={t('sites.newFromBlueprint')}
        className="max-w-lg"
      >
        {creating ? (
          <CreateProgress
            message={createMsg}
            cancelling={cancelling}
            onCancel={cancelCreate}
          />
        ) : bpList.length === 0 ? (
          <div className="flex flex-col gap-4">
            <p className="text-sm text-text-muted">{t('sites.blueprintNoBlueprints')}</p>
            <div className="flex justify-end">
              <Button type="button" onClick={() => setBpOpen(false)}>
                {t('common.cancel')}
              </Button>
            </div>
          </div>
        ) : (
          <form onSubmit={submitBlueprint} className="flex flex-col gap-4">
            <Field label={t('sites.blueprintSelect')}>
              <Dropdown
                ariaLabel={t('sites.blueprintSelect')}
                value={bpId}
                onChange={setBpId}
                options={bpList.map((b) => ({
                  value: b.id,
                  label: b.name,
                  hint: b.kind,
                }))}
              />
              <input type="hidden" name="blueprintId" value={bpId} />
            </Field>
            {/* A blueprint that makes no database has no database name to ask for. */}
            <div className={cn('grid grid-cols-1 gap-3', selectedBp?.createDatabase !== false && 'sm:grid-cols-2')}>
              <Field label={t('sites.folderName')}>
                <Input
                  name="name"
                  required
                  placeholder="my-site"
                  autoComplete="off"
                  spellCheck={false}
                  value={bpName}
                  onChange={(e) => setBpName(e.target.value)}
                />
              </Field>
              {selectedBp?.createDatabase !== false && (
                <Field label={t('sites.wpDbName')}>
                  <Input
                    name="dbName"
                    placeholder={sanitizeDbName(bpName || 'my-site')}
                    autoComplete="off"
                    spellCheck={false}
                  />
                </Field>
              )}
            </div>
            {bpOffersWordPress && wpVersionsApi && (
              <div className="flex flex-col gap-1.5 text-sm">
                <label htmlFor="bp-table-prefix" className="flex items-center gap-1.5 font-medium text-foreground">
                  {t('sites.wpTablePrefix')}
                  {!wpPrefixFeature.seen && <NewDot title={t('nav.newFeature')} />}
                </label>
                <Input
                  id="bp-table-prefix"
                  name="tablePrefix"
                  placeholder="wp_"
                  autoComplete="off"
                  spellCheck={false}
                  dir="ltr"
                  maxLength={32}
                  onFocus={wpPrefixFeature.markSeen}
                />
                <Hint className="text-xs">{t('sites.wpTablePrefixHint')}</Hint>
              </div>
            )}
            {bpOffersWordPress ? (
              <WordPressAdminFields enabled={bpAuto} onToggle={setBpAuto} />
            ) : (
              bpInspectCurrent?.hasSqlDump && (
                <p className="-mt-2 text-xs text-text-muted">{t('sites.blueprintHasDumpNote')}</p>
              )
            )}
            <p className="text-xs text-text-muted">
              {t('sites.blueprintCreatesNote', { dir: status?.projectsDir ?? '…' })}
            </p>
            {bpErr && <FieldError>{bpErr}</FieldError>}
            <div className="flex flex-wrap justify-end gap-2">
              <Button type="button" onClick={() => setBpOpen(false)}>
                {t('common.cancel')}
              </Button>
              <Button type="submit" variant="primary" disabled={!bpId}>
                {t('common.create')}
              </Button>
            </div>
          </form>
        )}
      </Modal>

      <Modal
        open={emptyOpen}
        onClose={() => setEmptyOpen(false)}
        title={t('sites.newEmpty')}
      >
        <form onSubmit={submitEmpty} className="flex flex-col gap-4">
          <Field label={t('sites.folderName')}>
            <Input name="name" required placeholder="my-site" autoComplete="off" />
          </Field>
          <p className="text-xs text-text-muted">{t('sites.emptyCreatesNote')}</p>
          {emptyErr && <FieldError>{emptyErr}</FieldError>}
          <div className="flex flex-wrap justify-end gap-2">
            <Button type="button" onClick={() => setEmptyOpen(false)}>
              {t('common.cancel')}
            </Button>
            <Button type="submit" variant="primary">
              {t('common.create')}
            </Button>
          </div>
        </form>
      </Modal>

      <Modal open={proxyOpen} onClose={() => setProxyOpen(false)} title={t('sites.newProxy')}>
        <form onSubmit={submitProxy} className="flex flex-col gap-4">
          <Field label={t('sites.proxyName')}>
            <Input name="name" required placeholder="grafana" autoComplete="off" />
          </Field>
          <Field label={t('sites.proxyPort')}>
            <Input name="port" required inputMode="numeric" placeholder="3000" autoComplete="off" className="max-w-40" />
          </Field>
          <Field label={t('sites.proxyDomain')}>
            <Input name="domain" placeholder={t('sites.proxyDomainPlaceholder')} autoComplete="off" />
          </Field>
          <p className="text-xs text-text-muted">{t('sites.proxyNote')}</p>
          {proxyErr && <FieldError>{proxyErr}</FieldError>}
          <div className="flex flex-wrap justify-end gap-2">
            <Button type="button" onClick={() => setProxyOpen(false)}>
              {t('common.cancel')}
            </Button>
            <Button type="submit" variant="primary">
              {t('common.create')}
            </Button>
          </div>
        </form>
      </Modal>

      <Modal
        open={nodeOpen}
        // While a create runs, closing hands it to the background toast (Cancel is the only stop).
        guardChanges={!creating}
        onClose={() => setNodeOpen(false)}
        title={t('sites.newNode')}
      >
        {creating ? (
          <CreateProgress
            message={createMsg} note={t('sites.nodeScaffoldNote')}
            cancelling={cancelling}
            onCancel={cancelCreate}
          />
        ) : (
          <form onSubmit={submitNode} className="flex flex-col gap-4">
            <Field label={t('sites.nodeFramework')}>
              <div
                role="radiogroup"
                aria-label={t('sites.nodeFramework')}
                className="grid grid-cols-2 gap-2 sm:grid-cols-4"
              >
                {NODE_CREATE_OPTIONS.map((opt) => {
                  const selected = nodeFramework === opt.id;
                  const label =
                    opt.id === 'node' ? t('sites.nodePlain') : opt.label;
                  return (
                    <button
                      key={opt.id}
                      type="button"
                      role="radio"
                      aria-checked={selected}
                      onClick={() => setNodeFramework(opt.id)}
                      className={cn(
                        'flex flex-col items-center gap-2 rounded-lg border p-3 text-center transition-colors',
                        selected
                          ? 'border-primary bg-primary/10 ring-1 ring-primary/30'
                          : 'border-border bg-surface/40 hover:border-foreground/20',
                      )}
                    >
                      <FrameworkLogo id={opt.id} size={24} title={label} />
                      <span className="text-2xs font-medium leading-tight text-foreground">
                        {label}
                      </span>
                    </button>
                  );
                })}
              </div>
            </Field>
            <Field label={t('sites.folderName')}>
              <Input name="name" required placeholder="my-app" autoComplete="off" />
            </Field>
            {projectRootField}
            <p className="text-xs text-text-muted">
              {t('sites.nodeCreatesNote', { dir: createDestDir })}
            </p>
            {nodeErr && <FieldError>{nodeErr}</FieldError>}
            <div className="flex flex-wrap justify-end gap-2">
              <Button type="button" onClick={() => setNodeOpen(false)}>
                {t('common.cancel')}
              </Button>
              <Button type="submit" variant="primary">
                {t('common.create')}
              </Button>
            </div>
          </form>
        )}
      </Modal>

      <Modal open={linkOpen} onClose={() => setLinkOpen(false)} title={t('sites.linkTitle')}>
        <form onSubmit={submitLink} className="flex flex-col gap-4">
          <Field label={t('sites.siteNameOptional')}>
            <Input name="name" placeholder={t('sites.defaultsFolderName')} autoComplete="off" />
          </Field>
          <p className="font-mono text-xs text-text-muted">{linkSource}</p>
          <div className="flex flex-wrap justify-end gap-2">
            <Button type="button" onClick={() => setLinkOpen(false)}>
              {t('common.cancel')}
            </Button>
            <Button type="submit" variant="primary" busy={linking}>
              {t('sites.link')}
            </Button>
          </div>
        </form>
      </Modal>

      <ConfirmModal
        open={ungroupTarget !== null}
        onClose={() => setUngroupTarget(null)}
        onConfirm={() => {
          if (ungroupTarget) confirmUngroupAll(ungroupTarget);
        }}
        title={t('sites.groups.ungroupAll')}
        message={t('sites.groups.ungroupAllConfirm', { title: ungroupTarget ?? '' })}
        confirmLabel={t('sites.groups.ungroupAll')}
        variant="primary"
      />

      <Modal open={cloneOpen} onClose={() => setCloneOpen(false)} title={t('sites.cloneTitle')}>
        <form onSubmit={submitClone} className="flex flex-col gap-4">
          <Field label={t('sites.repoUrl')}>
            <Input name="url" required placeholder="https://github.com/user/repo.git" autoComplete="off" />
          </Field>
          <Field label={t('sites.folderNameOptional')}>
            <Input name="name" placeholder={t('sites.defaultsRepoName')} autoComplete="off" />
          </Field>
          {projectRootField}
          <p className="text-xs text-text-muted">
            {t('sites.cloneNote', { dir: createDestDir })}
          </p>
          {cloneErr && <FieldError>{cloneErr}</FieldError>}
          <div className="flex flex-wrap justify-end gap-2">
            <Button type="button" onClick={() => setCloneOpen(false)}>
              {t('common.cancel')}
            </Button>
            <Button type="submit" variant="primary" busy={isBusy('site-clone')}>
              {t('sites.clone')}
            </Button>
          </div>
        </form>
      </Modal>
    </div>
  );
}
