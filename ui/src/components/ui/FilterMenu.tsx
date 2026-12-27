import { useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Button, NewDot } from '@/components/ui/primitives';
import { MENU_GROUP_LABEL, MENU_ITEM, MENU_ITEM_HOVER, MENU_SEPARATOR, MENU_SURFACE, MENU_MAX_HEIGHT, MenuScrollHint, useScrollHint } from '@/components/ui/menu';
import { computeMenuPosition, type MenuPosition } from '@/lib/menu-position';
import { useOpenPopup } from '@/lib/open-popups';
import { cn } from '@/lib/utils';

/**
 * The one list filter, shared by Sites and Services: a "Filters" button opens a menu of
 * sections (one pick each, with how many items it leaves), and the picks that narrow the list
 * show as removable chips next to the "Showing X of Y" line (FilterChips). Same menu surface,
 * rows, placement and keys as every other menu (components/ui/menu.tsx).
 */
export interface FilterOption {
  value: string;
  label: string;
  /** How many items picking it shows (within the other sections' picks). */
  count?: number;
}

export interface FilterSection {
  id: string;
  /** Section heading, also the chip's prefix ("Status"). */
  label: string;
  value: string;
  /** The pick that filters nothing ("all"): no chip, not counted as active. */
  allValue: string;
  options: FilterOption[];
  onChange: (value: string) => void;
}

export function activeFilters(sections: readonly FilterSection[]): Array<{ section: FilterSection; option: FilterOption }> {
  return sections.flatMap((section) => {
    if (section.value === section.allValue) return [];
    const option = section.options.find((o) => o.value === section.value);
    return option ? [{ section, option }] : [];
  });
}

const WIDTH = 248;

export function FilterMenu({
  sections,
  className,
  newDot,
  onOpen,
}: {
  sections: FilterSection[];
  className?: string;
  /** Show the "new" dot on the button (useSeenFeature title). */
  newDot?: string;
  onOpen?: () => void;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<MenuPosition | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const menuId = useId();
  const active = activeFilters(sections).length;

  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    const trigger = triggerRef.current;
    const list = listRef.current;
    if (!trigger || !list) return;
    setPos(
      computeMenuPosition({
        anchorRect: trigger.getBoundingClientRect(),
        menuSize: { width: list.offsetWidth || WIDTH, height: list.offsetHeight },
        viewport: { width: window.innerWidth, height: window.innerHeight },
        dir: document.documentElement.dir === 'rtl' ? 'rtl' : 'ltr',
      }),
    );
  }, [open]);

  useOpenPopup(open);
  useEffect(() => {
    if (!open) return;
    const close = () => setOpen(false);
    const onPointerDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (listRef.current?.contains(target) || triggerRef.current?.contains(target)) return;
      close();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' || e.key === 'Tab') {
        if (e.key === 'Escape') e.stopPropagation();
        close();
        if (e.key === 'Escape') triggerRef.current?.focus();
        return;
      }
      const items = [...(listRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]') ?? [])];
      if (items.length === 0) return;
      const idx = items.indexOf(document.activeElement as HTMLButtonElement);
      let next = -1;
      if (e.key === 'ArrowDown') next = (idx + 1) % items.length;
      else if (e.key === 'ArrowUp') next = (idx - 1 + items.length) % items.length;
      else if (e.key === 'Home') next = 0;
      else if (e.key === 'End') next = items.length - 1;
      if (next < 0) return;
      e.preventDefault();
      items[next].focus();
    };
    const onScroll = (e: Event) => {
      if (listRef.current?.contains(e.target as Node)) return;
      close();
    };
    document.addEventListener('mousedown', onPointerDown);
    document.addEventListener('keydown', onKey);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', close);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
      document.removeEventListener('keydown', onKey);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', close);
    };
  }, [open]);

  // Keyboard users land on the checked row of the first section once the menu is placed.
  const placed = pos !== null;
  useEffect(() => {
    if (!open || !placed) return;
    const list = listRef.current;
    (list?.querySelector<HTMLButtonElement>('[role="menuitemradio"][aria-checked="true"]') ??
      list?.querySelector<HTMLButtonElement>('[role="menuitemradio"]'))?.focus({ preventScroll: true });
  }, [open, placed]);
  const moreBelow = useScrollHint(listRef, open && placed);

  const rtl = document.documentElement.dir === 'rtl';
  const style: CSSProperties = pos
    ? {
        top: pos.top,
        left: pos.left,
        width: WIDTH,
        maxHeight: pos.maxHeight,
        transformOrigin: `${rtl ? 'right' : 'left'} ${pos.placement === 'above' ? 'bottom' : 'top'}`,
        ['--menu-dy' as string]: pos.placement === 'above' ? '4px' : '-4px',
      }
    : { top: 0, left: 0, width: WIDTH, visibility: 'hidden' };

  return (
    <>
      <Button
        ref={triggerRef}
        size="sm"
        variant={active > 0 ? 'outline' : 'ghost'}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? menuId : undefined}
        aria-label={active > 0 ? t('filters.buttonActive', { count: active }) : t('filters.button')}
        data-active={active > 0 ? '' : undefined}
        className={cn('shrink-0', className)}
        onClick={() => {
          if (!open) onOpen?.();
          setOpen((v) => !v);
        }}
      >
        <Icon name="filter" size={14} aria-hidden />
        <span>{t('filters.button')}</span>
        {active > 0 && (
          <span className="inline-flex min-w-4 items-center justify-center rounded-full bg-primary/15 px-1 text-2xs font-semibold tabular-nums text-primary">
            {active}
          </span>
        )}
        {newDot && <NewDot title={newDot} />}
      </Button>
      {open &&
        createPortal(
          <div
            ref={listRef}
            id={menuId}
            role="menu"
            aria-label={t('filters.button')}
            style={style}
            className={cn(MENU_SURFACE, MENU_MAX_HEIGHT, 'z-[var(--z-dropdown)]', pos && 'menu-in')}
          >
            {sections.map((section, i) => {
              const headingId = `${menuId}-${section.id}`;
              return (
                <div key={section.id} role="group" aria-labelledby={headingId} className={cn(i > 0 && MENU_SEPARATOR)}>
                  <div id={headingId} className={MENU_GROUP_LABEL}>
                    {section.label}
                  </div>
                  {section.options.map((option) => {
                    const checked = option.value === section.value;
                    const empty = option.count === 0 && !checked;
                    return (
                      <button
                        key={option.value}
                        type="button"
                        role="menuitemradio"
                        aria-checked={checked}
                        data-value={option.value}
                        onClick={() => {
                          setOpen(false);
                          triggerRef.current?.focus();
                          if (!checked) section.onChange(option.value);
                        }}
                        className={cn(MENU_ITEM, MENU_ITEM_HOVER, checked ? 'font-medium text-foreground' : empty ? 'text-text-muted' : 'text-foreground')}
                      >
                        <span className="flex size-4 shrink-0 items-center justify-center text-primary">
                          {checked && <Icon name="check" size={14} aria-hidden />}
                        </span>
                        <span className="min-w-0 flex-1 truncate">{option.label}</span>
                        {option.count !== undefined && (
                          <span className="shrink-0 text-xs tabular-nums text-text-muted">{option.count}</span>
                        )}
                      </button>
                    );
                  })}
                </div>
              );
            })}
            <MenuScrollHint show={moreBelow} />
          </div>,
          document.body,
        )}
    </>
  );
}

/**
 * The "Showing X of Y" line under a filtered list: the count, the active picks as chips and one
 * link that clears the search and every pick. A live region, so a screen reader hears the count.
 * Sites and Services share it.
 */
export function FilterSummary({
  text,
  sections,
  onClear,
  clearLabel,
}: {
  text: string;
  sections: readonly FilterSection[];
  onClear: () => void;
  clearLabel: string;
}) {
  return (
    <p className="-mt-2 text-xs text-text-muted" aria-live="polite" data-filter-summary>
      <span className="me-2">{text}</span>
      <FilterChips sections={sections} />
      <Button variant="link" size="sm" className="ms-2" onClick={onClear}>
        {clearLabel}
      </Button>
    </p>
  );
}

/**
 * The picks that narrow the list, as chips ("Status: Running ×"), each removable, plus "Clear
 * all" when more than one is on. Sits in the page's "Showing X of Y" line.
 */
export function FilterChips({ sections, onClearAll }: { sections: readonly FilterSection[]; onClearAll?: () => void }) {
  const { t } = useTranslation();
  const chips = activeFilters(sections);
  if (chips.length === 0) return null;
  return (
    <span className="inline-flex flex-wrap items-center gap-1.5 align-middle">
      {chips.map(({ section, option }) => (
        <span
          key={section.id}
          data-filter-chip={section.id}
          className="inline-flex h-6 items-center gap-1 rounded-full border border-border bg-surface ps-2.5 pe-0.5 text-xs text-text-secondary"
        >
          <span className="text-text-muted">{section.label}:</span>
          <span className="font-medium text-foreground">{option.label}</span>
          <button
            type="button"
            aria-label={t('filters.remove', { name: `${section.label}: ${option.label}` })}
            title={t('filters.remove', { name: `${section.label}: ${option.label}` })}
            onClick={() => section.onChange(section.allValue)}
            className="ms-0.5 inline-flex size-5 items-center justify-center rounded-full text-text-muted transition-colors hover:bg-foreground/[0.08] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
          >
            <Icon name="dismiss" size={11} aria-hidden />
          </button>
        </span>
      ))}
      {onClearAll && chips.length > 1 && (
        <Button variant="link" size="sm" onClick={onClearAll}>
          {t('filters.clearAll')}
        </Button>
      )}
    </span>
  );
}
