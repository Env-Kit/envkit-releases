import {
  MENU_ITEM,
  MENU_ITEM_DANGER,
  MENU_ITEM_HOVER,
  ACTION_MENU_MAX_HEIGHT,
  MENU_SURFACE,
  MENU_Z_INDEX,
  MenuScrollHint,
  useScrollHint,
} from '@/components/ui/menu';
import { useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import { Icon, type IconName } from '@/components/Icon';
import { Button, IconButton, NewDot, type IconButtonProps } from '@/components/ui/primitives';
import { computeMenuPosition, type MenuPosition } from '@/lib/menu-position';
import { useOpenPopup } from '@/lib/open-popups';
import { CONTEXT_ROW_SELECTOR, registerContextActions } from '@/lib/context-actions';
import { cn } from '@/lib/utils';

export interface OverflowTriggerProps {
  ref: RefObject<HTMLButtonElement | null>;
  'aria-haspopup': 'menu';
  'aria-expanded': boolean;
  'aria-controls': string | undefined;
  onClick: () => void;
}

export interface OverflowMenuItem {
  id: string;
  label: string;
  icon?: IconName;
  /** Destructive styling (danger text) — for remove/stop style actions. */
  danger?: boolean;
  disabled?: boolean;
  /** Show the "new" dot after the label; the value is its tooltip (see useSeenFeature). */
  newDot?: string;
  /** Longer explanation, shown as the item's hover hint. */
  title?: string;
  /**
   * A short second line under the label, always visible (also the item's aria-description).
   * Use it for why a disabled item can't be used: a disabled item gets no hover, so a `title`
   * on it never shows.
   */
  hint?: string;
  /** Its keyboard shortcut ("⌘D", "Ctrl+Shift+D"), shown at the end of the row like a native menu. */
  shortcut?: string;
  onSelect: () => void;
}

const WIDTH = 232;

/**
 * A "⋯" trigger + a small popover menu, rendered through a portal at a fixed
 * position so it escapes `overflow-hidden` ancestors.
 * Aligns to the trigger's end edge (RTL-aware) and opens below it, flipping
 * above when there isn't room below (#135 — `computeMenuPosition`). Closes on
 * outside click, Escape, page scroll and resize; ArrowUp/Down move between items.
 */
export function OverflowMenu({
  items,
  label,
  className,
  triggerText,
  triggerIcon,
  renderTrigger,
  onOpen,
  ...rest
}: {
  items: OverflowMenuItem[];
  /** Accessible name for the trigger (e.g. "More actions"). */
  label: string;
  className?: string;
  /**
   * A text button with a down arrow ("Open in ▾") instead of the "⋯" icon. An
   * empty string keeps just `triggerIcon` (the icon-only width of an ActionBar).
   */
  triggerText?: string;
  triggerIcon?: IconName;
  /** A custom trigger (a sidebar row): spread the props (ref + ARIA + onClick) onto a <button>. */
  renderTrigger?: (props: OverflowTriggerProps) => ReactNode;
  /** Called each time the menu opens (e.g. to note that an item was seen). */
  onOpen?: () => void;
} & Omit<IconButtonProps, 'children' | 'onClick' | 'className'>) {
  const [open, setOpenRaw] = useState(false);
  // Closing plays a short fade-out before the menu unmounts.
  const [closing, setClosing] = useState(false);
  const closeTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const setOpen = (next: boolean | ((v: boolean) => boolean)) => {
    const value = typeof next === 'function' ? next(open) : next;
    clearTimeout(closeTimer.current);
    if (value) {
      if (!open) onOpen?.();
      setClosing(false);
      setOpenRaw(true);
    } else if (open) {
      setClosing(true);
      closeTimer.current = setTimeout(() => {
        setOpenRaw(false);
        setClosing(false);
      }, 110);
    }
  };
  useEffect(() => () => clearTimeout(closeTimer.current), []);
  // Right-clicking the row or card this menu sits in offers the same items (the
  // app's context menu, components/ui/ContextMenu.tsx).
  const itemsRef = useRef(items);
  itemsRef.current = items;
  useEffect(() => {
    const row = triggerRef.current?.closest(CONTEXT_ROW_SELECTOR);
    if (!row) return;
    return registerContextActions(row, () => itemsRef.current.map(({ id, label, icon, danger, disabled, onSelect }) => ({ id, label, icon, danger, disabled, onSelect })));
  }, []);
  // null until the rendered menu has been measured; it stays hidden until then.
  const [pos, setPos] = useState<MenuPosition | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const menuId = useId();

  // Measure after the menu renders (hidden) and place it before the first paint.
  // offsetWidth/Height, not getBoundingClientRect: the zoom-in entry animation
  // scales the box, which would under-report its size.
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

  const rtl = document.documentElement.dir === 'rtl';
  const style: CSSProperties = pos
    ? {
        top: pos.top,
        left: pos.left,
        width: WIDTH,
        maxHeight: pos.maxHeight,
        overflowY: pos.maxHeight !== undefined ? 'auto' : undefined,
        // Grow out of the trigger's corner.
        transformOrigin: `${rtl ? 'left' : 'right'} ${pos.placement === 'above' ? 'bottom' : 'top'}`,
        ['--menu-dy' as string]: pos.placement === 'above' ? '4px' : '-4px',
      }
    : { top: 0, left: 0, width: WIDTH, visibility: 'hidden' };

  useOpenPopup(open);
  useEffect(() => {
    if (!open) return;
    const close = () => setOpen(false);
    const onPointerDown = (e: MouseEvent) => {
      const t = e.target as Node;
      if (listRef.current?.contains(t) || triggerRef.current?.contains(t)) return;
      close();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        close();
        triggerRef.current?.focus();
        return;
      }
      if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
      const buttons = [...(listRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)') ?? [])];
      if (buttons.length === 0) return;
      e.preventDefault();
      const idx = buttons.indexOf(document.activeElement as HTMLButtonElement);
      const next = e.key === 'ArrowDown' ? (idx + 1) % buttons.length : (idx - 1 + buttons.length) % buttons.length;
      buttons[next].focus();
    };
    // Page scroll moves the trigger away from the fixed menu, so close — but not
    // when the scroll is the menu's own list (it scrolls when height-capped).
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

  // Focus the first item so keyboard users land inside the menu — once it is
  // placed: it renders hidden for measuring, and a hidden element can't take focus.
  const placed = pos !== null;
  useEffect(() => {
    if (!open || !placed) return;
    listRef.current?.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')?.focus({ preventScroll: true });
  }, [open, placed]);

  const moreBelow = useScrollHint(listRef, open && placed);

  const triggerA11y = {
    'aria-haspopup': 'menu' as const,
    'aria-expanded': open,
    'aria-controls': open ? menuId : undefined,
    onClick: () => setOpen((v) => !v),
  };
  return (
    <>
      {renderTrigger ? (
        renderTrigger({ ref: triggerRef, ...triggerA11y })
      ) : triggerText !== undefined ? (
        <Button
          ref={triggerRef}
          size="sm"
          title={triggerText ? undefined : label}
          aria-label={triggerText ? undefined : label}
          className={cn(!triggerText && 'w-8 px-0', className)}
          {...triggerA11y}
        >
          {triggerIcon && <Icon name={triggerIcon} />}
          {triggerText}
          {triggerText && <Icon name="chevronDown" size={14} className="opacity-70" />}
        </Button>
      ) : (
        <IconButton
          ref={triggerRef}
          title={label}
          aria-label={label}
          className={className}
          {...triggerA11y}
          {...rest}
        >
          <Icon name="more" />
        </IconButton>
      )}
      {open &&
        createPortal(
          <ul
            ref={listRef}
            id={menuId}
            role="menu"
            aria-label={label}
            style={{ ...style, zIndex: MENU_Z_INDEX }}
            // Entrance only once measured and placed (pos), or it plays while
            // hidden and the menu pops in half-grown.
            className={cn(
              MENU_SURFACE,
              ACTION_MENU_MAX_HEIGHT,
              'min-w-44',
              pos && (closing ? 'menu-out pointer-events-none' : 'menu-in'),
            )}
          >
            {items.map((item) => (
              <li key={item.id} role="none">
                <button
                  type="button"
                  role="menuitem"
                  // The label truncates (long translations, #223): the full text on hover.
                  title={item.title ?? item.label}
                  aria-description={item.hint}
                  disabled={item.disabled}
                  onClick={() => {
                    setOpen(false);
                    // The item goes away with the menu: a dialog it opens gives the focus back to
                    // the "⋯" button when it closes, not to nothing.
                    triggerRef.current?.focus({ preventScroll: true });
                    item.onSelect();
                  }}
                  className={cn(
                    MENU_ITEM,
                    'disabled:pointer-events-none',
                    // with a hint, only the icon + label dim, so the reason stays readable
                    !item.hint && 'disabled:opacity-50',
                    item.danger ? MENU_ITEM_DANGER : cn('text-foreground', MENU_ITEM_HOVER),
                  )}
                >
                  {item.icon && <Icon name={item.icon} size={15} className={cn('shrink-0 opacity-80', item.hint && item.disabled && 'opacity-40')} />}
                  {item.hint ? (
                    <span className="flex min-w-0 flex-col">
                      <span className={cn('truncate', item.disabled && 'opacity-50')}>{item.label}</span>
                      <span className="whitespace-normal text-xs text-text-muted">{item.hint}</span>
                    </span>
                  ) : (
                    <span className="truncate">{item.label}</span>
                  )}
                  {item.newDot && <NewDot title={item.newDot} />}
                  {item.shortcut && (
                    <kbd className={cn('ms-auto shrink-0 ps-4 font-sans text-[11px] tracking-wide text-text-muted', item.disabled && 'opacity-50')}>
                      <bdi dir="ltr">{item.shortcut}</bdi>
                    </kbd>
                  )}
                </button>
              </li>
            ))}
            <MenuScrollHint show={moreBelow} />
          </ul>,
          document.body,
        )}
    </>
  );
}
