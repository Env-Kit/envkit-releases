import { useRef, type KeyboardEvent, type ReactNode } from 'react';
import { useSlidingIndicator } from '@/lib/use-sliding-indicator';
import { cn } from '@/lib/utils';

export interface TabDef<T extends string> {
  id: T;
  label: ReactNode;
  /** Shown but not selectable (e.g. a mail with no HTML part); skipped by the arrow keys. */
  disabled?: boolean;
}

export function tabId(prefix: string, id: string): string {
  return `${prefix}-tab-${id}`;
}

export function tabPanelId(prefix: string, id: string): string {
  return `${prefix}-panel-${id}`;
}

/** Props to spread on a panel so it pairs with its tab for screen readers. */
export function tabPanelProps(prefix: string, id: string) {
  return {
    role: 'tabpanel' as const,
    id: tabPanelId(prefix, id),
    'aria-labelledby': tabId(prefix, id),
  };
}

/**
 * Shared horizontal tab strip. Same visual language as the hand-rolled strips
 * it replaces (border-b track, primary underline on the active tab), plus the
 * a11y the copies lacked: roving tabindex (one tab stop for the whole list),
 * Arrow/Home/End navigation (direction-aware for RTL), `aria-controls`/ids
 * pairing with `tabPanelProps`, and horizontal scrolling on narrow widths.
 */
export function Tabs<T extends string>({
  tabs,
  active,
  onSelect,
  idPrefix,
  className,
  size = 'default',
  'aria-label': ariaLabel,
}: {
  tabs: TabDef<T>[];
  active: T;
  onSelect: (id: T) => void;
  /** Stable id prefix pairing tabs with their panels (tabPanelProps). */
  idPrefix: string;
  className?: string;
  /** `sm`: the compact strip inside a panel header (text-xs). */
  size?: 'default' | 'sm';
  'aria-label'?: string;
}) {
  const listRef = useRef<HTMLDivElement>(null);
  const indicator = useSlidingIndicator(listRef, '[aria-selected="true"]', [active, tabs.length]);

  const focusTab = (index: number, step: 1 | -1 = 1) => {
    // Skip disabled tabs in the direction of travel (at most one full lap).
    for (let n = 0; n < tabs.length; n++) {
      const clamped = (((index + n * step) % tabs.length) + tabs.length) % tabs.length;
      if (tabs[clamped].disabled) continue;
      const el = listRef.current?.querySelectorAll<HTMLButtonElement>('[role="tab"]')[clamped];
      el?.focus();
      onSelect(tabs[clamped].id);
      return;
    }
  };

  const onKeyDown = (e: KeyboardEvent<HTMLButtonElement>, index: number) => {
    const rtl = document.documentElement.dir === 'rtl';
    const next = rtl ? 'ArrowLeft' : 'ArrowRight';
    const prev = rtl ? 'ArrowRight' : 'ArrowLeft';
    if (e.key === next) focusTab(index + 1);
    else if (e.key === prev) focusTab(index - 1, -1);
    else if (e.key === 'Home') focusTab(0);
    else if (e.key === 'End') focusTab(tabs.length - 1, -1);
    else return;
    e.preventDefault();
  };

  return (
    <div
      ref={listRef}
      role="tablist"
      aria-label={ariaLabel}
      aria-orientation="horizontal"
      // overflow-y-hidden: overflow-x-auto alone computes overflow-y to auto, and
      // the tabs' -mb-px overhang then showed a stray vertical scrollbar thumb.
      className={cn('relative isolate flex gap-1 overflow-x-auto overflow-y-hidden border-b border-border', className)}
    >
      {/* The underline glides to the selected tab rather than jumping. */}
      {indicator && (
        <span
          aria-hidden
          className="pointer-events-none flex items-end"
          style={indicator}
        >
          <span className="h-0.5 w-full rounded-full bg-primary" />
        </span>
      )}
      {tabs.map((tb, i) => {
        const selected = active === tb.id;
        return (
          <button
            key={tb.id}
            type="button"
            role="tab"
            id={tabId(idPrefix, tb.id)}
            aria-selected={selected}
            aria-controls={tabPanelId(idPrefix, tb.id)}
            tabIndex={selected ? 0 : -1}
            disabled={tb.disabled}
            onClick={() => onSelect(tb.id)}
            onKeyDown={(e) => onKeyDown(e, i)}
            className={cn(
              '-mb-px inline-flex shrink-0 items-center gap-1.5 rounded-t-md border-b-2 border-transparent font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60 disabled:cursor-not-allowed disabled:opacity-40',
              size === 'sm' ? 'px-3 py-2 text-xs' : 'px-3.5 py-2 text-sm',
              selected ? 'text-primary' : 'text-text-secondary hover:text-foreground',
            )}
          >
            {tb.label}
          </button>
        );
      })}
    </div>
  );
}
