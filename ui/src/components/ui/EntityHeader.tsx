import type { ReactNode } from 'react';
import { Link } from 'react-router-dom';
import { Icon } from '@/components/Icon';
import { OverflowMenu, type OverflowMenuItem } from '@/components/ui/OverflowMenu';
import { Panel } from '@/components/ui/primitives';
import { cn } from '@/lib/utils';

export interface EntityMeta {
  key: string;
  label: string;
  /** A string is drawn as a mono chip (LTR); a node (port chips, a picker) is drawn as given. */
  value: ReactNode;
  /** Full text for a truncated value (a path). */
  title?: string;
  /** Takes the rest of the row and truncates (a path). */
  grow?: boolean;
}

/**
 * The one header for a detail page (Site, Service, Database engine): a back
 * link, the logo, the title with its StatusPill, the actions, and a meta row
 * of mono chips. The meta row always starts with the version, so the version
 * sits in the same place on every detail page.
 *
 * Actions: `actions` holds ONE primary button and at most two secondary ones
 * (plus icon-only utilities); anything more goes in `more` (the "…" menu).
 * The action group never wraps onto its own row: the title truncates first.
 * `footer` is drawn as given under the meta row, inside the card (Site
 * detail's everyday tools, a failure callout, install progress).
 */
export function EntityHeader({
  back,
  logo,
  title,
  status,
  subtitle,
  actions,
  more,
  moreLabel,
  meta,
  footer,
  fluidActions = false,
  className,
}: {
  back?: { to: string; label: string };
  logo: ReactNode;
  title: string;
  status?: ReactNode;
  subtitle?: ReactNode;
  actions?: ReactNode;
  more?: OverflowMenuItem[];
  moreLabel?: string;
  meta?: EntityMeta[];
  footer?: ReactNode;
  /** The actions measure their own room (an `ActionBar` that folds into icons/menu): give them the free width. */
  fluidActions?: boolean;
  className?: string;
}) {
  const metaRows = meta?.filter((m) => m.value !== null && m.value !== undefined && m.value !== '') ?? [];
  return (
    <>
      {back && (
        <Link
          to={back.to}
          className="inline-flex w-fit items-center gap-1 rounded text-sm text-text-secondary transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
        >
          <Icon name="chevronLeft" size={14} className="rtl:-scale-x-100" />
          {back.label}
        </Link>
      )}
      <Panel flush className={className}>
        {/* The name keeps room for itself (min width): actions that do not fit beside it wrap under
            it instead of squeezing the title to a sliver (a service with five header actions at 900 px). */}
        <header className={cn('flex items-center gap-x-4 gap-y-3 p-5', !fluidActions && 'flex-wrap')}>
          <div className="shrink-0">{logo}</div>
          <div className={cn('min-w-[11rem]', fluidActions ? 'shrink' : 'flex-1')}>
            <div className="flex min-w-0 items-center gap-2.5">
              <h2 className="min-w-0 truncate text-xl font-semibold tracking-tight text-foreground" title={title}>
                {title}
              </h2>
              {status && <div className="flex shrink-0 items-center">{status}</div>}
            </div>
            {subtitle && <div className="mt-1.5 min-w-0 text-sm text-text-muted">{subtitle}</div>}
          </div>
          {(actions || (more && more.length > 0)) && (
            <div className={cn('flex flex-nowrap items-center justify-end gap-2', fluidActions ? 'min-w-0 flex-1' : 'ms-auto shrink-0')}>
              {actions}
              {more && more.length > 0 && <OverflowMenu size="sm" label={moreLabel ?? ''} items={more} />}
            </div>
          )}
        </header>
        {metaRows.length > 0 && (
          <dl className="flex flex-wrap items-center gap-x-5 gap-y-2 border-t border-border/60 bg-background/30 px-5 py-2.5 text-xs">
            {metaRows.map((m) => (
              <div key={m.key} className={cn('flex min-w-0 items-center gap-2', m.grow && 'flex-1')}>
                <dt className="shrink-0 text-text-muted">{m.label}</dt>
                <dd className="min-w-0">
                  {typeof m.value === 'string' ? (
                    <span
                      dir="ltr"
                      title={m.title}
                      className="block min-w-0 truncate rounded-md bg-background/60 px-1.5 py-0.5 font-mono text-text-secondary ring-1 ring-inset ring-border select-text"
                    >
                      {m.value}
                    </span>
                  ) : (
                    m.value
                  )}
                </dd>
              </div>
            ))}
          </dl>
        )}
        {footer}
      </Panel>
    </>
  );
}
