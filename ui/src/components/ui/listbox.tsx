import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode, type RefObject } from 'react';
import { Icon, type IconName } from '@/components/Icon';
import { MENU_ITEM, MENU_ITEM_ACTIVE, MENU_Z_INDEX } from '@/components/ui/menu';
import { computeMenuPosition, type MenuPosition } from '@/lib/menu-position';
import { useOpenPopup } from '@/lib/open-popups';
import { cn } from '@/lib/utils';

/*
 * What the two form pickers share: Dropdown (choose one) and Combobox (type, with suggestions).
 * Where the list goes, when it closes, and what a row looks like.
 */

/** Matches the lists' `min-w-[12rem]`. */
const MIN_LIST_WIDTH = 192;
/** Options with a second line: room to read it, under a trigger that may be 7rem wide. */
export const HINT_LIST_WIDTH = 288;

/**
 * Places a portaled list under its control (above when there is no room below), lined up with the
 * control's START edge, and closes it on a press outside, a resize, or a page scroll that would
 * leave it behind. `follow`: move with the scroll instead (a text field scrolls itself into view
 * while the user types). `count` re-measures the list when its rows change.
 */
export function useAnchoredList({
  open,
  onClose,
  anchorRef,
  listRef,
  count,
  align = 'start',
  follow = false,
  minWidth = MIN_LIST_WIDTH,
}: {
  open: boolean;
  onClose: () => void;
  anchorRef: RefObject<HTMLElement | null>;
  listRef: RefObject<HTMLElement | null>;
  count: number;
  align?: 'start' | 'end';
  follow?: boolean;
  minWidth?: number;
}): { style: CSSProperties; placed: boolean } {
  // null until the rendered list has been measured; it stays hidden until then.
  const [pos, setPos] = useState<(MenuPosition & { width: number }) | null>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  useOpenPopup(open);

  const placeRef = useRef<() => void>(() => {});
  placeRef.current = () => {
    const anchor = anchorRef.current;
    const list = listRef.current;
    if (!anchor || !list) return;
    const rect = anchor.getBoundingClientRect();
    const width = Math.min(Math.max(rect.width, minWidth), window.innerWidth - 16);
    // Measure without the cap of the previous placement (rows may have come or gone).
    const cap = list.style.maxHeight;
    list.style.maxHeight = '';
    // The second lines wrap at this width, so the height is only right with it.
    list.style.width = `${width}px`;
    const height = list.offsetHeight;
    list.style.maxHeight = cap;
    const rtl = document.documentElement.dir === 'rtl';
    const next = computeMenuPosition({
      anchorRect: rect,
      menuSize: { width, height },
      viewport: { width: window.innerWidth, height: window.innerHeight },
      // computeMenuPosition aligns to the trigger's END edge; a select list lines
      // up with its START edge, which is the end edge of the opposite direction.
      dir: align === 'end' ? (rtl ? 'rtl' : 'ltr') : rtl ? 'ltr' : 'rtl',
      gap: 4,
    });
    setPos({ ...next, width });
  };

  useLayoutEffect(() => {
    if (open) placeRef.current();
    else setPos(null);
  }, [open, count]);

  useEffect(() => {
    if (!open) return;
    const inside = (target: EventTarget | null) =>
      !!target && (anchorRef.current?.contains(target as Node) || listRef.current?.contains(target as Node));
    const onPointerDown = (e: MouseEvent) => {
      if (!inside(e.target)) closeRef.current();
    };
    // The list is fixed: page scroll would leave it behind, so close (or follow), but not
    // when the scroll is the list's own, or the text field's as its text gets long.
    const onScroll = (e: Event) => {
      if (inside(e.target)) return;
      if (follow) placeRef.current();
      else closeRef.current();
    };
    const onResize = () => closeRef.current();
    document.addEventListener('mousedown', onPointerDown);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', onResize);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', onResize);
    };
  }, [open, follow, anchorRef, listRef]);

  // Above a Modal (the control may sit inside one), below toasts.
  const style: CSSProperties = pos
    ? { top: pos.top, left: pos.left, width: pos.width, maxHeight: pos.maxHeight, zIndex: MENU_Z_INDEX }
    : { top: 0, left: 0, visibility: 'hidden' };
  return { style, placed: pos !== null };
}

/** One row of a picker list: label, an optional second line, a check on the current value. */
export function ListOption({
  id,
  value,
  label,
  hint,
  icon,
  dir,
  selected,
  active,
  disabled,
  onActive,
  onChoose,
}: {
  id: string;
  value: string;
  label: ReactNode;
  hint?: string;
  icon?: IconName;
  dir?: 'ltr' | 'rtl';
  selected: boolean;
  active: boolean;
  disabled?: boolean;
  onActive: () => void;
  onChoose: () => void;
}) {
  return (
    <li role="none">
      <div
        id={id}
        role="option"
        aria-selected={selected}
        aria-disabled={disabled || undefined}
        data-value={value}
        onMouseEnter={() => !disabled && onActive()}
        // Keep the focus on the control (a click would otherwise blur it first).
        onMouseDown={(e) => e.preventDefault()}
        onClick={onChoose}
        dir={dir}
        className={cn(
          MENU_ITEM,
          'cursor-default items-start justify-between',
          disabled
            ? 'cursor-not-allowed text-text-muted opacity-60'
            : cn(active && MENU_ITEM_ACTIVE, selected ? 'text-primary' : 'text-text-secondary'),
        )}
      >
        {icon && <Icon name={icon} size={14} className="mt-0.5 shrink-0" aria-hidden />}
        <span className="flex min-w-0 flex-1 flex-col">
          <span className="truncate font-medium">{label}</span>
          {hint && (
            <span title={hint} className="line-clamp-3 break-words text-xs text-text-muted">
              {hint}
            </span>
          )}
        </span>
        {selected && <Icon name="check" size={14} className="mt-0.5 shrink-0" />}
      </div>
    </li>
  );
}
