import { memo, useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useLocation } from 'react-router-dom';
import { Icon } from '@/components/Icon';
import { ServiceLogo } from '@/components/ServiceLogo';
import { StateMark, useStateLabel } from '@/components/dashboard/StateMark';
import { NewDot, SearchInput, StatusDot } from '@/components/ui/primitives';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSeenAfterVisit } from '@/lib/seen-feature';
import { BUNDLED_RUNTIME } from '@/lib/constants';
import { tEngine } from '@/lib/engine-i18n';
import type { ServiceState } from '@/lib/dashboard-model';
import { useIdleVersions } from '@/lib/idle-versions';
import { mysqlEngineName, mysqlLogoId } from '@/lib/mysql-engine';
import { DEFAULT_SERVICE_FILTERS, filterServices, matchesServiceQuery } from '@/lib/service-filters';
import { useServiceQuery } from '@/lib/use-service-query';
import { runtimeStatus, useStore } from '@/lib/store';
import { useHiddenItems } from '@/lib/hidden-items';
import { useSlidingIndicator } from '@/lib/use-sliding-indicator';
import { cn } from '@/lib/utils';
import { useTransitionNavigate } from '@/lib/view-transition';
import { SERVICE_CATEGORIES, serviceCategoryOf, type ServiceCategory } from '../../../../shared/service-categories';
import { coerceWebServer, isWebServerId } from '../../../../shared/web-server';

/** What the nav says about a service: a live state, "installed" (no process), inactive web server, installed without an active version, or not installed. */
type NavState = ServiceState | 'ready' | 'inactive' | 'idle' | 'missing';

interface NavItem {
  id: string;
  name: string;
  logoId: string;
  /** Searched too, so the list and the overview grid match the same query. */
  description: string;
  installed: boolean;
  state: NavState;
}

const itemClass =
  'group relative flex h-9 w-full min-w-0 cursor-pointer items-center gap-2.5 rounded-lg px-2.5 text-start text-sm transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60';

/** NewDot id for hiding services from the side list. */
export const SERVICES_NAV_HIDE_FEATURE = 'feat-services-nav-hide';

function Trailing({ state }: { state: NavState }) {
  return (
    <span className="flex shrink-0 items-center transition-opacity group-hover/row:opacity-0 group-has-[:focus-visible]/row:opacity-0 group-has-[[aria-expanded=true]]/row:opacity-0">
      <TrailingMark state={state} />
    </span>
  );
}

function TrailingMark({ state }: { state: NavState }) {
  const { t } = useTranslation();
  const stateLabel = useStateLabel();
  if (state === 'missing') {
    return (
      <Icon
        name="plus"
        size={12}
        role="img"
        aria-hidden={false}
        aria-label={t('services.nav.notInstalled')}
        className="shrink-0 text-text-muted opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100"
      />
    );
  }
  if (state === 'idle')
    return (
      <span className="flex shrink-0 items-center" title={t('serviceDetail.noVersionActive')}>
        <StatusDot size="xs" state="notSetUp" />
        <span className="sr-only">{t('serviceDetail.noVersionActive')}</span>
      </span>
    );
  if (state === 'ready') return null;
  if (state === 'inactive') return <span className="shrink-0 text-xs text-text-muted">{t('services.status.inactive')}</span>;
  return (
    <span className="flex shrink-0 items-center" title={stateLabel(state)}>
      <StateMark state={state} />
      <span className="sr-only">{stateLabel(state)}</span>
    </span>
  );
}

/**
 * The Services page's own sub-navigation: every service, grouped by category
 * in catalog order (never by state, so nothing jumps while it starts), with a
 * live state mark. Installed services read at full strength; the rest are
 * quieter and show "+" on hover. Overview is the catalog grid.
 */
export const ServicesNav = memo(function ServicesNav() {
  const { t } = useTranslation();
  const { pathname: routePath } = useLocation();
  // The row clicked last is the current one at once: the highlight starts gliding on
  // the click, while the detail pane renders in the router's transition. Waiting for the
  // route instead started the glide only after the new pane's mount (80-250 ms of main
  // thread on Linux, w47probe plan), so it jumped in two or three frames.
  const [pending, setPending] = useState<string | null>(null);
  useEffect(() => setPending(null), [routePath]);
  const pathname = pending ?? routePath;
  const { status, config, starting, rowErrors, refresh } = useStore();
  const { runAction } = useAction();
  // Shared with the overview grid: typing here filters the cards too.
  const [query, setQuery] = useServiceQuery();
  const selectedWeb = coerceWebServer(config?.general?.web_server);
  // Hidden services: the same config list the overview grid uses. Hiding one here
  // takes it out of this list into "Hidden (N)" below; it never stops or uninstalls it.
  const hiddenItems = useHiddenItems(config?.general, envkit.settings.save, refresh);
  const hidden = hiddenItems.services;
  // The dot sits on the open service's "⋯" for one visit of Services.
  const hideFeature = useSeenAfterVisit(SERVICES_NAV_HIDE_FEATURE);

  const idleVersions = useIdleVersions(status?.bundledServices);

  const { groups, hiddenRows } = useMemo(() => {
    const items: NavItem[] = (status?.bundledServices ?? []).map((svc) => {
      const runtime = BUNDLED_RUNTIME[svc.id] as string | undefined;
      const rt = runtime ? runtimeStatus(status, runtime) : undefined;
      const idle = svc.installed ? undefined : idleVersions[svc.id]?.[0];
      const state: NavState = !svc.installed
        ? idle
          ? 'idle'
          : 'missing'
        : isWebServerId(svc.id) && svc.id !== selectedWeb
          ? 'inactive'
          : starting.has(svc.id)
            ? 'starting'
            : !rt
              ? 'ready'
              : rt.state === 'running'
                ? 'running'
                : rt.state === 'error' || rowErrors.has(svc.id)
                  ? 'error'
                  : 'stopped';
      const version = svc.installed ? svc.installedVersion : idle;
      return {
        id: svc.id,
        name: svc.id === 'mysql' && version ? mysqlEngineName(version) : svc.name,
        logoId: svc.id === 'mysql' ? mysqlLogoId(version) : svc.id,
        description: tEngine(svc.description),
        installed: svc.installed || Boolean(idle),
        state,
      };
    });
    const matched = filterServices(
      items.map((i) => ({ ...i, running: i.state === 'running' })),
      DEFAULT_SERVICE_FILTERS,
    ).filter((i) => matchesServiceQuery([i.name, i.id, i.description], query, i.id));
    // Hidden services leave the category groups for the Hidden section at the end,
    // the open one included, so nothing moves under the pointer when the page changes.
    const shown = matched.filter((i) => !hidden.has(i.id));
    const byCat = new Map<ServiceCategory, NavItem[]>();
    for (const item of shown) {
      const cat = serviceCategoryOf(item.id);
      byCat.set(cat, [...(byCat.get(cat) ?? []), item]);
    }
    return {
      groups: SERVICE_CATEGORIES.filter((c) => byCat.has(c)).map((c) => ({ category: c, items: byCat.get(c)! })),
      hiddenRows: matched.filter((i) => hidden.has(i.id)),
    };
  }, [status, selectedWeb, starting, rowErrors, query, t, hidden, idleVersions]); // t: descriptions are translated

  // The Hidden section is folded until opened, and opens by itself for a hidden service's page.
  const activeHidden = hiddenRows.some((i) => pathname === `/services/${i.id}`);
  const [hiddenOpen, setHiddenOpen] = useState(false);
  const showHiddenRows = hiddenOpen || activeHidden;

  const onHide = useCallback(
    (id: string, name: string, hide: boolean) => {
      hideFeature.markSeen();
      void runAction({
        key: `hide-service-${id}`,
        label: hide ? t('sites.hide.hide') : t('sites.hide.unhide'),
        successMessage: hide ? t('services.nav.hiddenToast', { name }) : t('sites.hide.shown', { name }),
        startToast: false,
        run: () => hiddenItems.setHidden('services', id, hide),
      });
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [hiddenItems.setHidden, runAction, t, hideFeature.markSeen],
  );

  const overviewActive = pathname === '/services';
  const navigate = useTransitionNavigate();
  const go = useCallback(
    (to: string) => {
      setPending(to);
      return navigate(to);
    },
    [navigate],
  );
  const listRef = useRef<HTMLDivElement>(null);
  const pill = useSlidingIndicator(listRef, '[data-nav-current]', [pathname, groups, hiddenRows, showHiddenRows]);

  const row = (item: NavItem, isHidden: boolean) => (
    <NavRow
      key={item.id}
      item={item}
      active={pathname === `/services/${item.id}`}
      hidden={isHidden}
      onGo={go}
      onHide={onHide}
      // One dot for the feature: after the open service's name (and on its Hide item).
      newDot={!hideFeature.seen && pathname === `/services/${item.id}`}
    />
  );

  return (
    <nav aria-label={t('nav.services')} className="flex min-h-0 flex-col gap-3">
      <SearchInput
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder={t('services.nav.filter')}
        aria-label={t('services.nav.filter')}
      />

      <div ref={listRef} className="relative isolate flex flex-col gap-3">
        {pill && <span aria-hidden style={pill} className="rounded-lg bg-surface shadow-sm" />}
      {/* Buttons, not <a href>: Chromium would surface the file://…#/route URL as a hover bubble. */}
      <button
        type="button"
        onClick={() => void go('/services')}
        aria-current={overviewActive ? 'page' : undefined}
        data-nav-current={overviewActive ? '' : undefined}
        className={cn(
          itemClass,
          'font-medium',
          // The row keeps its hover fill while it is the current one: the highlight is still
          // gliding over from the old row, and dropping the fill on click left it blank meanwhile.
          overviewActive ? 'text-foreground hover:bg-surface/60' : 'text-text-secondary hover:bg-surface/60 hover:text-foreground',
        )}
      >
        <Icon name="navServices" size={16} className={cn('shrink-0', overviewActive && 'text-primary')} aria-hidden />
        <span className="truncate">{t('services.nav.overview')}</span>
      </button>

      <div className="flex flex-col gap-4">
        {groups.map(({ category, items }) => (
          <div key={category} className="flex flex-col gap-0.5">
            <span className="px-2.5 pb-1 text-xs font-medium text-text-muted">{t(`services.category.${category}`)}</span>
            {items.map((item) => row(item, false))}
          </div>
        ))}
        {groups.length === 0 && hiddenRows.length === 0 && (
          <p className="px-2.5 text-xs text-text-muted">{t('services.nav.noMatch')}</p>
        )}
        {hiddenRows.length > 0 && (
          <div className="flex flex-col gap-0.5">
            <button
              type="button"
              data-hidden-toggle
              aria-expanded={showHiddenRows}
              onClick={() => {
                hideFeature.markSeen();
                setHiddenOpen(!showHiddenRows);
              }}
              disabled={activeHidden}
              title={showHiddenRows ? t('hidden.hideAgainHint') : t('hidden.showHint')}
              className="flex h-7 items-center gap-1.5 rounded-md px-2.5 text-start text-xs font-medium text-text-muted transition-colors hover:text-text-secondary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60 disabled:cursor-default disabled:hover:text-text-muted"
            >
              <Icon name="eyeOff" size={12} aria-hidden />
              <span className="truncate">{t('hidden.toggle', { count: hiddenRows.length })}</span>
              <Icon
                name="chevronDown"
                size={12}
                aria-hidden
                className={cn('ms-auto shrink-0 transition-transform duration-200', !showHiddenRows && '-rotate-90 rtl:rotate-90')}
              />
            </button>
            {showHiddenRows && hiddenRows.map((item) => row(item, true))}
          </div>
        )}
      </div>
      </div>
    </nav>
  );
});

/**
 * One service in the side list: the row navigates; its "⋯" (shown on hover or focus, in place
 * of the state mark) and a right-click both offer Hide / Unhide.
 */
const NavRow = memo(function NavRow({
  item,
  active,
  hidden,
  onGo,
  onHide,
  newDot,
}: {
  item: NavItem;
  active: boolean;
  hidden: boolean;
  onGo: (to: string) => Promise<void>;
  onHide: (id: string, name: string, hide: boolean) => void;
  newDot: boolean;
}) {
  const { t } = useTranslation();
  const nameId = useId();
  return (
    <div
      data-context-row
      data-service={item.id}
      data-nav-current={active ? '' : undefined}
      data-hidden={hidden ? '' : undefined}
      className={cn(
        'group/row flex min-w-0 items-center rounded-lg transition-colors',
        // Hover fill on the row (the "⋯" sits in it), kept on the current row: the highlight is
        // still gliding over from the old row, and dropping the fill on click left it blank.
        'hover:bg-surface/60',
      )}
    >
      <button
        type="button"
        onClick={() => void onGo(`/services/${item.id}`)}
        aria-current={active ? 'page' : undefined}
        className={cn(
          itemClass,
          'flex-1 pe-1',
          active
            ? 'font-medium text-foreground'
            : item.installed && !hidden
              ? 'text-text-secondary hover:text-foreground'
              : 'text-text-muted hover:text-text-secondary',
        )}
      >
        <span
          className={cn(
            'flex shrink-0 transition-opacity',
            (!item.installed || hidden) && !active && 'opacity-55 grayscale-[35%] group-hover/row:opacity-100 group-hover/row:grayscale-0',
          )}
        >
          <ServiceLogo id={item.logoId} size={18} title={item.name} />
        </span>
        <span id={nameId} className="min-w-0 flex-1 truncate">{item.name}</span>
        {newDot && <NewDot title={t('nav.newFeature')} />}
        <Trailing state={item.state} />
      </button>
      <div
        className={cn(
          'relative -ms-8 flex w-8 shrink-0 justify-center opacity-0 transition-opacity group-hover/row:opacity-100 group-has-[:focus-visible]/row:opacity-100 has-[[aria-expanded=true]]:opacity-100',
        )}
      >
        <OverflowMenu
          label={t('sites.moreActions')}
          items={[
            {
              id: 'hide',
              label: hidden ? t('sites.hide.unhide') : t('sites.hide.hide'),
              icon: hidden ? 'eye' : 'eyeOff',
              newDot: newDot ? t('nav.newFeature') : undefined,
              onSelect: () => onHide(item.id, item.name, !hidden),
            },
          ]}
          // A quiet trigger (no border) in the row. "More actions" + the row's name as its
          // description: the name stays out of the label, so a text match finds the row.
          renderTrigger={(menu) => (
            <button
              {...menu}
              type="button"
              aria-label={t('sites.moreActions')}
              aria-describedby={nameId}
              title={t('sites.moreActions')}
              className="flex size-7 items-center justify-center rounded-md text-text-muted transition-colors hover:bg-surface hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
            >
              <Icon name="more" size={14} aria-hidden />
            </button>
          )}
        />
      </div>
    </div>
  );
});
