import { useEffect, useState, type RefObject } from 'react';
import { Icon } from '@/components/Icon';

/*
 * The one menu surface: Dropdown lists, OverflowMenu, ContextMenu and the title-bar Theme /
 * Language pickers (both Dropdowns) all draw the same box, item, separator and group heading.
 * Every list is portaled to <body> at a fixed position
 * (no overflow container clips it), placed by lib/menu-position.ts (RTL-aware, flips above), and
 * capped in height with its own scroll and a scroll hint.
 */

/**
 * Where an action menu stacks: above a dialog, below toasts, the same as Dropdown. Its trigger (or
 * the right-clicked field) may sit inside a Modal; with --z-dropdown the menu opened behind the
 * dialog and its button looked dead (Servers → Port forwarding, 1.0.13).
 */
export const MENU_Z_INDEX = 'calc(var(--z-modal) + 1)';

/**
 * The popover box: raised surface, one border, one soft shadow, 8 px radius, 4 px inset. The
 * border is `border-border-raised` (opaque, globals.css): with fills clipped to the padding box, the
 * translucent `border` token over whatever sits behind a floating list would be darker than the
 * list itself in dark mode and the rim would vanish.
 */
export const MENU_SURFACE =
  'fixed overflow-y-auto overscroll-contain rounded-lg border border-border-raised bg-surface-raised p-1 text-sm shadow-xl shadow-black/25';

/** Tallest a picker list (Dropdown) gets before it scrolls (and never taller than the window). */
export const MENU_MAX_HEIGHT = 'max-h-[min(18rem,calc(100vh-1rem))]';

/** Action menus (kebab, right-click) are short: capped only by the window, so they never scroll needlessly. */
export const ACTION_MENU_MAX_HEIGHT = 'max-h-[calc(100vh-1rem)]';

/** One row: 32 px minimum, neutral hover/keyboard highlight (mint stays for the selected row). */
export const MENU_ITEM =
  'flex min-h-8 w-full items-center gap-2.5 rounded-md px-2.5 py-1.5 text-start text-sm transition-colors focus-visible:outline-none';

/** The highlight of the row under the pointer or the keyboard. */
export const MENU_ITEM_ACTIVE = 'bg-foreground/[0.06]';
export const MENU_ITEM_HOVER = 'hover:bg-foreground/[0.06] focus-visible:bg-foreground/[0.06]';
export const MENU_ITEM_DANGER = 'text-danger hover:bg-danger/10 focus-visible:bg-danger/10';

/** A rule above every group of items but the first. */
export const MENU_SEPARATOR = 'mt-1 border-t border-border/70 pt-1';

/** The heading of a group of options (the native <optgroup> label). */
export const MENU_GROUP_LABEL = 'px-2.5 pb-1 pt-2 text-2xs font-semibold uppercase tracking-wide text-text-muted';

/** True while the list can still scroll further down. */
export function useScrollHint(ref: RefObject<HTMLElement | null>, active: boolean): boolean {
  const [more, setMore] = useState(false);
  useEffect(() => {
    const el = ref.current;
    if (!active || !el) {
      setMore(false);
      return;
    }
    const update = () => setMore(el.scrollHeight - el.clientHeight - el.scrollTop > 2);
    update();
    el.addEventListener('scroll', update, { passive: true });
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(update);
    ro?.observe(el);
    return () => {
      el.removeEventListener('scroll', update);
      ro?.disconnect();
    };
  }, [ref, active]);
  return more;
}

/**
 * The scroll hint at the foot of a capped menu: a chevron pinned to the bottom edge while more
 * rows sit below. Decorative (the list itself is scrollable by keyboard and pointer).
 */
export function MenuScrollHint({ show }: { show: boolean }) {
  if (!show) return null;
  return (
    <li
      role="none"
      aria-hidden
      className="pointer-events-none sticky -bottom-1 -mx-1 -mb-1 flex h-5 items-center justify-center border-t border-border/70 bg-surface-raised text-text-muted"
    >
      <Icon name="chevronDown" size={12} />
    </li>
  );
}
