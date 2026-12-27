import { memo } from 'react';
import { useTranslation } from 'react-i18next';
import { Link, useNavigate } from 'react-router-dom';
import { SiteIcon } from '@/components/SiteIcon';
import { Icon } from '@/components/Icon';
import { ActionBar } from '@/components/ui/ActionBar';
import { Button, Empty, IconButton, Panel } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { trackSiteOpen } from '@/lib/analytics';
import { envkit } from '@/lib/envkit';
import { revealFolderLabelKey } from '@/lib/reveal-folder';
import { siteStackLabel } from '@/lib/framework';
import { noteRecentSite } from '@/lib/recent-sites';
import type { Site } from '@/lib/types';
import { cn } from '@/lib/utils';
import { siteUrl } from '@/lib/site-url';

/** What the Sites page does on arrival from the Dashboard's empty state. */
export type SitesIntent = 'new' | 'link';

const linkClass =
  'rounded-md px-1.5 py-1 text-xs font-medium text-text-secondary transition-colors hover:bg-surface hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60';

/**
 * One site: logo · hostname · stack, and the three things people open it for —
 * the site, its folder, the editor. memo'd on the site object, which the store
 * only replaces when the sites list actually changes.
 */
const SiteRow = memo(function SiteRow({ site }: { site: Site }) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const disabled = site.enabled === false;
  const isProxy = site.framework === 'proxy';
  const url = siteUrl(site);
  const php = site.php_version;

  return (
    <li className={cn('flex min-h-11 min-w-0 items-center gap-1 px-2 py-1', disabled && 'opacity-60')}>
      <Link
        to={`/sites/${encodeURIComponent(site.name)}`}
        className="-mx-1 flex min-w-0 flex-1 items-center gap-3 rounded-md px-1 py-1 transition-colors hover:bg-surface focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
      >
        <span className="flex size-8 shrink-0 items-center justify-center rounded-md bg-surface-raised/60">
          <SiteIcon site={site} size={18} />
        </span>
        <span className="flex min-w-0 flex-col">
          <span className="flex min-w-0 items-center gap-1.5">
            <span dir="ltr" className="truncate text-sm font-medium text-foreground">
              {site.hostname}
            </span>
            {site.favorite && (
              <Icon name="starFilled" size={12} className="shrink-0 text-warning" role="img" aria-hidden={false} aria-label={t('sites.favorite')} />
            )}
          </span>
          <span className="flex min-w-0 items-center gap-1.5 text-xs text-text-muted">
            <span className="truncate">{disabled ? t('sites.disabled') : siteStackLabel(site, t)}</span>
            {php && !disabled && (
              <>
                <span aria-hidden>·</span>
                <span className="shrink-0 font-mono">{t('sites.phpVersion', { version: php })}</span>
              </>
            )}
          </span>
        </span>
      </Link>
      <Button
        busy={isBusy(`open-${site.name}`)}
        size="sm"
        variant="outline"
        disabled={disabled}
        aria-label={`${t('dashboard.sites.open')} ${site.hostname}`}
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
      {!isProxy && (
        <Button
          busy={isBusy(`editor-${site.name}`)}
          size="sm"
          variant="ghost"
          aria-label={`${t('sites.openInEditor')}: ${site.hostname}`}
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
          <Icon name="code" size={14} />
          {t('dashboard.sites.editor')}
        </Button>
      )}
      {!isProxy && (
        <IconButton
          busy={isBusy(`explorer-${site.name}`)}
          size="sm"
          label={t(revealFolderLabelKey(envkit.platform))}
          onClick={() =>
            runAction({
              key: `explorer-${site.name}`,
              label: t(revealFolderLabelKey(envkit.platform)),
              successToast: false,
              run: () => envkit.site.openInExplorer(site.name),
            })
          }
        >
          <Icon name="folder" size={14} />
        </IconButton>
      )}
    </li>
  );
});

/**
 * The sites people actually work on, on top of the home page: favorites first, then the
 * ones opened last (lib/recent-sites.ts), capped — "View all" goes to the Sites page.
 */
export const HomeSites = memo(function HomeSites({
  shown,
  total,
  canServe,
  allHidden = false,
}: {
  shown: Site[];
  total: number;
  /** Every site is hidden: say so instead of "no sites yet". */
  allHidden?: boolean;
  /** Services are installed — New project is the page's primary action (else Install services is). */
  canServe: boolean;
}) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const go = (intent: SitesIntent) => navigate('/sites', { state: { intent } });

  return (
    <Panel aria-labelledby="home-sites" className="@container flex min-w-0 flex-col p-5">
      <div className="mb-3 flex items-center justify-between gap-3">
        <h2 id="home-sites" className="flex items-baseline gap-2 text-base font-semibold text-foreground">
          {t('nav.sites')}
          {total > 0 && <span className="text-sm font-normal tabular-nums text-text-muted">{total}</span>}
        </h2>
        {total > 0 && (
          <Link to="/sites" className={linkClass}>
            {t('dashboard.viewAllSites')}
          </Link>
        )}
      </div>
      {total === 0 && allHidden ? (
        <Empty align="start" className="py-5">
          <p className="text-text-secondary">{t('sites.hide.allHidden')}</p>
        </Empty>
      ) : total === 0 ? (
        <Empty align="start" className="py-5">
          <p className="text-text-secondary">{t('dashboard.sitesEmpty')}</p>
          <ActionBar
            label={t('nav.sites')}
            items={[
              { id: 'new', label: t('sites.newProject'), icon: 'plus', variant: canServe ? 'primary' : 'ghost', priority: 20, onSelect: () => go('new') },
              { id: 'link', label: t('sites.addExisting'), icon: 'folder', priority: 10, onSelect: () => go('link') },
            ]}
          />
        </Empty>
      ) : (
        <ul aria-labelledby="home-sites" className="-mx-2 grid gap-x-6 gap-y-0.5 @3xl:grid-cols-2">
          {shown.map((site) => (
            <SiteRow key={site.name} site={site} />
          ))}
        </ul>
      )}
    </Panel>
  );
});
