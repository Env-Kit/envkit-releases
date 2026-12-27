import { useRef, type KeyboardEvent, type ReactNode } from 'react';
import { useSlidingIndicator } from '@/lib/use-sliding-indicator';
import { cn } from '@/lib/utils';

export interface SectionNavItem<T extends string> {
  id: T;
  label: string;
  /** Leading mark (an `Icon`, a tool logo). Drawn in the brand colour while selected when it uses currentColor. */
  icon?: ReactNode;
  /** Small trailing mark (a "new" dot, a count). */
  trailing?: ReactNode;
}

export interface SectionNavGroup<T extends string> {
  /** Sentence-case group label; omit for an unlabelled first group (e.g. Overview). */
  label?: string;
  items: SectionNavItem<T>[];
}

/**
 * The one section navigation for a page with more sections than fit a tab row
 * (Settings, Tools, Site detail). A vertical list with sentence-case group
 * labels; the selected item carries the brand tint (selection is one of the
 * Signal Rule's meanings) and a gliding highlight, plus `aria-current`.
 *
 * `wrap`: the list sits in a `@container` and, below `@3xl`, becomes wrapped
 * rows (no group labels) so every section stays visible at the minimum window
 * size instead of scrolling sideways out of view.
 *
 * Keyboard: every item is a tab stop; Arrow keys (Up/Down, and Left/Right in
 * the wrapped form, RTL-aware), Home and End move focus between items.
 * `idPrefix` gives each item the id `<prefix>-tab-<id>` so a panel can name
 * itself with `aria-labelledby`.
 */
export function SectionNav<T extends string>({
  label,
  groups,
  active,
  onSelect,
  idPrefix,
  wrap = false,
  className,
}: {
  /** Accessible name of the `<nav>` landmark. */
  label: string;
  groups: SectionNavGroup<T>[];
  active: T;
  onSelect: (id: T) => void;
  idPrefix?: string;
  wrap?: boolean;
  className?: string;
}) {
  const listRef = useRef<HTMLDivElement>(null);
  const flat = groups.flatMap((g) => g.items);
  const pill = useSlidingIndicator(listRef, '[aria-current="page"]', [active, flat.length]);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const buttons = Array.from(listRef.current?.querySelectorAll<HTMLButtonElement>('button[data-section-item]') ?? []);
    const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (at < 0) return;
    const rtl = getComputedStyle(e.currentTarget).direction === 'rtl';
    let next: number | null = null;
    if (e.key === 'ArrowDown') next = at + 1;
    else if (e.key === 'ArrowUp') next = at - 1;
    else if (e.key === 'ArrowRight') next = rtl ? at - 1 : at + 1;
    else if (e.key === 'ArrowLeft') next = rtl ? at + 1 : at - 1;
    else if (e.key === 'Home') next = 0;
    else if (e.key === 'End') next = buttons.length - 1;
    if (next === null) return;
    e.preventDefault();
    buttons[(next + buttons.length) % buttons.length]?.focus();
  };

  return (
    <nav aria-label={label} className={className}>
      <div
        ref={listRef}
        onKeyDown={onKeyDown}
        className={cn(
          'relative isolate flex flex-col gap-4',
          wrap && 'flex-row flex-wrap gap-1 @3xl:flex-col @3xl:flex-nowrap @3xl:gap-4',
        )}
      >
        {pill && <span aria-hidden style={pill} className="rounded-lg bg-primary/10" />}
        {groups.map((group, gi) => (
          <div
            key={group.label ?? gi}
            role="group"
            aria-label={group.label}
            className={wrap ? 'contents @3xl:flex @3xl:flex-col @3xl:gap-0.5' : 'flex flex-col gap-0.5'}
          >
            {group.label && (
              <span
                aria-hidden
                className={cn('px-2.5 pb-1 text-xs font-medium text-text-muted', wrap && 'hidden @3xl:block')}
              >
                {group.label}
              </span>
            )}
            {group.items.map((item) => {
              const current = item.id === active;
              return (
                <button
                  key={item.id}
                  type="button"
                  data-section-item=""
                  id={idPrefix ? `${idPrefix}-tab-${item.id}` : undefined}
                  aria-controls={idPrefix && current ? `${idPrefix}-panel-${item.id}` : undefined}
                  aria-current={current ? 'page' : undefined}
                  onClick={() => onSelect(item.id)}
                  className={cn(
                    'group relative flex min-w-0 cursor-pointer items-center gap-2.5 rounded-lg px-2.5 text-start text-sm transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60',
                    wrap ? 'h-8 w-auto shrink-0 @3xl:h-9 @3xl:w-full' : 'h-9 w-full',
                    current ? 'font-medium text-foreground' : 'text-text-secondary hover:bg-surface/60 hover:text-foreground',
                  )}
                >
                  {item.icon && (
                    <span
                      aria-hidden
                      className={cn(
                        'flex shrink-0',
                        current ? 'text-primary' : 'text-text-muted group-hover:text-text-secondary',
                      )}
                    >
                      {item.icon}
                    </span>
                  )}
                  <span className="truncate" title={item.label}>
                    {item.label}
                  </span>
                  {item.trailing && <span className="ms-auto flex shrink-0 items-center ps-1">{item.trailing}</span>}
                </button>
              );
            })}
          </div>
        ))}
      </div>
    </nav>
  );
}
