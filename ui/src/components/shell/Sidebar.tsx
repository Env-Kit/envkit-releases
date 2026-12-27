import { useEffect, useRef, useState, type ComponentProps, type ReactNode } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Badge, NewDot } from '@/components/ui/primitives';
import { useTooltip } from '@/components/ui/Tooltip';
import { envkit } from '@/lib/envkit';
import { useStore } from '@/lib/store';
import { isFeatureSeen, useSeenFeature } from '@/lib/seen-feature';
import { navBadgeId } from '@/lib/fresh-install';
import { prefetchRoute } from '@/lib/prefetch-routes';
import { prefetchDatabasesDetails } from '@/lib/databases-cache';
import { useSlidingIndicator } from '@/lib/use-sliding-indicator';
import { useTransitionNavigate } from '@/lib/view-transition';
import { cn } from '@/lib/utils';
import { FOLDED_GROUPS_KEY, NAV_GROUPS, SETTINGS_ITEM, isNavActive, parseFoldedGroups, shownGroupItems, sitesBadge, toggleFoldedGroup, useAbsentItems, type NavItem } from './nav';
import { SIDEBAR_FOOTER_ICON, SidebarSupport } from './SupportCard';
import { ENVKIT_DISCORD_URL, ENVKIT_TRUSTPILOT_REVIEW_URL } from '@/lib/constants';
import { OverflowMenu, type OverflowMenuItem } from '@/components/ui/OverflowMenu';
import { FeatureRequestModal } from '@/components/FeatureRequest';
import { track } from '@/lib/analytics';
import { useHiddenNav } from '@/lib/sidebar-hidden';

/** A row's tooltip needs its own hook, and `renderItem` runs inside a map. */
function RailTooltip({
  label,
  children,
}: {
  label: string | undefined;
  children: (props: ComponentProps<'button'>) => ReactNode;
}) {
  const { triggerProps, tooltip } = useTooltip(label, { placement: 'side' });
  return (
    <>
      {children(triggerProps)}
      {tooltip}
    </>
  );
}

export function Sidebar({
  collapsed,
}: {
  collapsed: boolean;
}) {
  const { status, bootError } = useStore();
  const { t } = useTranslation();
  const go = useTransitionNavigate();
  const absent = useAbsentItems();
  const hiddenNav = useHiddenNav();
  const { pathname } = useLocation();
  // "New feature" dot on Sites — clears once the user opens the Sites area.
  const siteFeature = useSeenFeature('feat-site-debug-window');
  // The site count rides the Sites row (it used to be a separate "N projects"
  // line at the foot of the rail). Read from the shared status snapshot — no poll.
  const badge = sitesBadge(status ? (status.sites?.length ?? 0) : null, Boolean(bootError));
  const badgeLabel = badge?.tone === 'danger' ? t('sidebar.error') : badge?.text;
  // The active highlight glides between items in the scrolling list (Settings,
  // pinned outside it, keeps its own background).
  const listRef = useRef<HTMLDivElement>(null);
  const navigate = useNavigate();
  // Unread mail rides the Mailpit row; a clicked new-mail notification opens it.
  const [mailUnread, setMailUnread] = useState(0);
  // Asked again when Mailpit starts, stops or is uninstalled: a stopped one pushes no numbers.
  const mailState = status?.services.find((s) => s.name === 'mailpit')?.state;
  useEffect(() => {
    void envkit.mailpit.unread().then(setMailUnread).catch(() => undefined);
  }, [mailState]);
  useEffect(() => {
    const offStats = envkit.mailpit.onStats(({ unread }) => setMailUnread(unread));
    const offOpen = envkit.mailpit.onOpen(({ id }) => navigate(`/mailpit?id=${encodeURIComponent(id)}`));
    return () => {
      offStats();
      offOpen();
    };
  }, [navigate]);
  // Section groups the user folded, remembered on this machine (the icon rail ignores them).
  const [folded, setFolded] = useState<Set<string>>(() => {
    try {
      return parseFoldedGroups(localStorage.getItem(FOLDED_GROUPS_KEY));
    } catch {
      return new Set();
    }
  });
  const toggleGroup = (id: string) =>
    setFolded((prev) => {
      const next = toggleFoldedGroup(prev, id);
      try {
        localStorage.setItem(FOLDED_GROUPS_KEY, JSON.stringify([...next]));
      } catch {
        /* storage off: folds last for this window only */
      }
      return next;
    });
  const pill = useSlidingIndicator(listRef, '[aria-current="page"]', [pathname, collapsed, folded]);

  const renderItem = (item: NavItem, rowClass?: string) => {
    const active = isNavActive(item.to, pathname);
    const pinned = item.to === SETTINGS_ITEM.to;
    const isSites = item.to === '/sites';
    // Only the Sites item carries a newId today; show the dot until it's seen.
    const showNew = Boolean(item.newId) && !siteFeature.seen;
    const label = t(item.key);
    // Collapsed: the count can't sit on the icon (the NEW dot owns that corner),
    // so it goes into the tooltip / accessible name instead.
    // Mailpit's unread count goes the same way (its badge is hidden with the labels).
    const collapsedLabel =
      isSites && badgeLabel
        ? `${label} (${badgeLabel})`
        : item.to === '/mailpit' && mailUnread > 0
          ? `${label} (${t('mailpit.unread', { count: mailUnread })})`
          : label;
    return (
      // A <button> (not an <a href>) so Electron/Chromium never exposes the
      // resolved file://…/index.html#/route as a hover tooltip / status bubble.
      // The tooltip (collapsed only) shows just the menu label.
      <RailTooltip key={item.to} label={collapsed ? collapsedLabel : undefined}>
        {(tip) => (
          <button
            {...tip}
            type="button"
            data-tour-nav={item.to}
            onMouseEnter={() => {
              void prefetchRoute(item.to);
              if (item.to === '/databases') prefetchDatabasesDetails(status);
            }}
            // Capture: the tooltip's own onFocus sits on the bubble phase.
            onFocusCapture={() => {
              void prefetchRoute(item.to);
              if (item.to === '/databases') prefetchDatabasesDetails(status);
            }}
            onClick={() => {
              if (item.newId) siteFeature.markSeen();
              void go(item.to);
            }}
            aria-label={collapsed ? collapsedLabel : undefined}
            aria-current={active ? 'page' : undefined}
            className={cn(
              'relative flex h-[30px] w-full cursor-pointer items-center gap-2.5 rounded-lg px-3 text-start text-[0.8125rem] font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60',
              active
                ? cn('text-foreground', pinned && 'bg-surface shadow-sm')
                : 'text-text-secondary hover:bg-surface/60 hover:text-foreground',
              rowClass,
            )}
          >
            <span className={cn('relative flex shrink-0', active && 'text-primary')}>
              <Icon name={item.icon} />
              {/* Collapsed: dot rides the icon's top-right corner. */}
              {collapsed && showNew && <NewDot className="absolute -end-1 -top-1" title={t('nav.sitesNewHint')} />}
            </span>
            {/* Always rendered: the label and its badges fade with the rail's width (no jump). */}
            <span aria-hidden={collapsed || undefined} className={cn('flex min-w-0 flex-1 items-center gap-2.5 overflow-hidden whitespace-nowrap', railFade(collapsed))}>
            <span className="min-w-0 flex-1 truncate rtl:-my-1 rtl:py-1">{label}</span>
            {showNew && <NewDot title={t('nav.sitesNewHint')} />}
            {isSites && badge && (
              <span title={badge.tone === 'danger' ? t('sidebar.error') : undefined} className="shrink-0">
                <Badge count tone={badge.tone === 'danger' ? 'danger' : 'neutral'}>
                  <span aria-hidden={badge.tone === 'danger' ? true : undefined}>{badge.text}</span>
                  {badge.tone === 'danger' && <span className="sr-only">{t('sidebar.error')}</span>}
                </Badge>
              </span>
            )}
            {item.to === '/mailpit' && mailUnread > 0 && (
              <span title={t('mailpit.unread', { count: mailUnread })} className="shrink-0">
                <Badge count tone="accent">{mailUnread > 99 ? '99+' : mailUnread}</Badge>
              </span>
            )}
            {item.badge && !isFeatureSeen(navBadgeId(item.to)) && (
              // Compact: a 16 px pill so the NEW rows are no taller than the others.
              <Badge tone="accent" className="h-4 shrink-0 px-1.5 py-0 text-[0.625rem] font-semibold uppercase tracking-wide">
                {t(item.badge)}
              </Badge>
            )}
            </span>
          </button>
        )}
      </RailTooltip>
    );
  };

  return (
    <aside
      className={cn(
        'app-chrome flex shrink-0 flex-col overflow-hidden border-e border-border bg-background/85 px-3 py-3 short:py-2',
        // The width glides (labels fade out first, then back in once there is room).
        'transition-[width] duration-300 ease-[cubic-bezier(0.16,1,0.3,1)]',
        // SIDEBAR_WIDTH_PX (nav.ts): the longest label + NEW badge in every language fits.
        collapsed ? 'w-16' : 'w-[13.5rem]',
      )}
    >
      <nav className="flex min-h-0 flex-1 flex-col gap-2" aria-label={t('ux3.mainNav')}>
        {/* Grouped by what the user is doing. The spacing tightens with the
            window height (short/shorter) so it fits; below that it scrolls,
            and the support card + Settings stay pinned underneath. */}
        <div
          ref={listRef}
          className="relative isolate -mx-1 flex min-h-0 flex-1 flex-col gap-2.5 overflow-y-auto overflow-x-hidden px-1 short:gap-1.5"
        >
          {pill && <span aria-hidden style={pill} className="rounded-lg bg-surface shadow-sm" />}
          {NAV_GROUPS.map((group) => {
            const labelId = `nav-group-${group.id}`;
            const itemsId = `nav-group-items-${group.id}`;
            const items = group.items.filter((i) => (!hiddenNav.includes(i.to) || isNavActive(i.to, pathname)) && !absent.includes(i.to) && (!i.secretsApi || !!envkit.secrets) && (!i.filesApi || !!envkit.files));
            const isFolded = !collapsed && Boolean(group.labelKey) && folded.has(group.id);
            const shown = shownGroupItems(items, isFolded, pathname);
            // A folded group still says it holds something new.
            const hiddenNew = isFolded && items.some((i) => i.badge && !isFeatureSeen(navBadgeId(i.to)) && !shown.includes(i));
            return (
              <div
                key={group.id}
                role="group"
                aria-labelledby={group.labelKey ? labelId : undefined}
                className="flex flex-col gap-0.5"
              >
                {group.labelKey && (
                  // One box for both looks, its height easing between them: the foldable label
                  // (wide) and, on the icon rail, a hairline between groups. Cross-faded.
                  <span
                    className={cn(
                      'relative block overflow-hidden transition-[height] duration-300 ease-[cubic-bezier(0.16,1,0.3,1)]',
                      collapsed ? 'h-[5px]' : 'h-6',
                    )}
                  >
                    <button
                      type="button"
                      tabIndex={collapsed ? -1 : undefined}
                      aria-hidden={collapsed || undefined}
                      aria-expanded={!isFolded}
                      aria-controls={itemsId}
                      onClick={() => toggleGroup(group.id)}
                      className={cn(
                        'group/head flex h-6 w-full cursor-pointer items-center gap-1 rounded-md px-3 text-start text-2xs font-medium text-text-muted transition-colors hover:text-text-secondary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60',
                        collapsed ? 'pointer-events-none opacity-0' : railFade(false),
                      )}
                    >
                      <span id={labelId} className="min-w-0 truncate whitespace-nowrap">
                        {t(group.labelKey)}
                      </span>
                      {hiddenNew && <NewDot title={t('nav.newFeature')} />}
                      <Icon
                        name="chevronDown"
                        size={11}
                        aria-hidden
                        className={cn(
                          'shrink-0 transition-[transform,opacity] duration-200',
                          isFolded ? '-rotate-90 opacity-80 rtl:rotate-90' : 'opacity-0 group-hover/head:opacity-80 group-focus-visible/head:opacity-80',
                        )}
                      />
                    </button>
                    <span
                      aria-hidden
                      className={cn(
                        'absolute inset-x-3 top-0 h-px bg-border transition-opacity duration-200',
                        collapsed ? 'opacity-100 delay-100' : 'opacity-0',
                      )}
                    />
                  </span>
                )}
                <div id={itemsId} className="flex flex-col gap-0.5">
                  {shown.map((i) => renderItem(i))}
                </div>
              </div>
            );
          })}
        </div>
        {/* Pinned footer: the community menu, the one support ask (renders nothing unless its
            remote rules pass) and Settings. */}
        {/* Wide: one row, Settings with the two small asks beside it. Icon rail: a column. */}
        <div className={cn('flex shrink-0 gap-0.5 border-t border-border pt-2', collapsed ? 'flex-col' : 'items-center')}>
          <div className={cn('min-w-0 flex-1', collapsed && 'order-last')}>{renderItem(SETTINGS_ITEM, collapsed ? undefined : 'pe-1.5')}</div>
          <CommunityMenu collapsed={collapsed} />
          <SidebarSupport collapsed={collapsed} />
        </div>
      </nav>
    </aside>
  );
}

/**
 * Community: one small menu with every "ask" in one place (the Discord strip, the top
 * bar's review star and "Request a feature" moved here). Join Discord, Request a feature (the
 * FeatureRequest dialog), Leave a review. Discord's mark is drawn in the rail's own colour like
 * every other icon there (the blue pulled the eye in a theme with no blue).
 */
function CommunityMenu({ collapsed }: { collapsed: boolean }) {
  const { t } = useTranslation();
  const label = t('discord.sidebar');
  const [featureOpen, setFeatureOpen] = useState(false);
  const items: OverflowMenuItem[] = [
    {
      id: 'discord',
      label: t('discord.join'),
      icon: 'discord',
      onSelect: () => void envkit.shell.openExternal(ENVKIT_DISCORD_URL),
    },
    { id: 'feature', label: t('featureRequest.button'), icon: 'plus', onSelect: () => setFeatureOpen(true) },
    {
      id: 'review',
      label: t('discord.review'),
      icon: 'star',
      title: t('topbar.reviewTitle'),
      onSelect: () => {
        // Same source as before the review moved here from the top bar (TrustpilotSource in
        // shared/analytics-events.ts has no 'sidebar'; renderer-only change).
        track('feedback.trustpilot_click', { from: 'topbar' });
        void envkit.shell.openExternal(ENVKIT_TRUSTPILOT_REVIEW_URL);
      },
    },
  ];
  return (
    <>
      <OverflowMenu
        items={items}
        label={label}
        renderTrigger={(menu) => (
          // One small icon button beside Settings (a full row on the icon rail), named by its tooltip.
          <RailTooltip label={label}>
            {(tip) => (
              <button {...tip} {...menu} type="button" aria-label={label} className={SIDEBAR_FOOTER_ICON(collapsed)}>
                <Icon name="discord" />
              </button>
            )}
          </RailTooltip>
        )}
      />
      <FeatureRequestModal open={featureOpen} onClose={() => setFeatureOpen(false)} />
    </>
  );
}

/**
 * The rail's labels: out fast when collapsing (gone before the width gets tight), back in after
 * a short delay when expanding (once there is room, so they never show squeezed).
 */
function railFade(collapsed: boolean): string {
  return collapsed ? 'opacity-0 transition-opacity duration-100' : 'opacity-100 transition-opacity duration-200 delay-150';
}
