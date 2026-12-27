import {
  MENU_ITEM,
  MENU_ITEM_DANGER,
  MENU_ITEM_HOVER,
  ACTION_MENU_MAX_HEIGHT,
  MENU_SEPARATOR,
  MENU_SURFACE,
  MENU_Z_INDEX,
  MenuScrollHint,
  useScrollHint,
} from '@/components/ui/menu';
import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { NewDot } from '@/components/ui/primitives';
import { copyText } from '@/lib/clipboard';
import { useOpenPopup } from '@/lib/open-popups';
import { contextActionsFor, type ContextAction } from '@/lib/context-actions';
import { envkit } from '@/lib/envkit';
import { cn } from '@/lib/utils';

const TEXT_INPUTS = new Set(['text', 'search', 'url', 'email', 'password', 'number', 'tel', '']);
const MARGIN = 6;

type Editable = HTMLInputElement | HTMLTextAreaElement;

function editableOf(el: Element | null): Editable | HTMLElement | null {
  if (el instanceof HTMLTextAreaElement) return el;
  if (el instanceof HTMLInputElement && TEXT_INPUTS.has(el.type)) return el;
  const ce = el?.closest<HTMLElement>('[contenteditable=""],[contenteditable="true"]');
  return ce ?? null;
}

function isReadOnly(el: Editable | HTMLElement): boolean {
  if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) return el.readOnly || el.disabled;
  return false;
}

function selectedIn(el: Editable | HTMLElement): string {
  if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
    const { selectionStart: s, selectionEnd: e } = el;
    // A password's text is never offered for copying.
    if (el instanceof HTMLInputElement && el.type === 'password') return '';
    return s !== null && e !== null ? el.value.slice(s, e) : '';
  }
  return window.getSelection()?.toString() ?? '';
}

async function pasteInto(el: Editable | HTMLElement) {
  let text: string;
  try {
    text = await navigator.clipboard.readText();
  } catch {
    return;
  }
  el.focus();
  // insertText keeps undo and fires the input event React listens to.
  if (document.execCommand('insertText', false, text)) return;
  if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
    el.setRangeText(text, el.selectionStart ?? el.value.length, el.selectionEnd ?? el.value.length, 'end');
    el.dispatchEvent(new Event('input', { bubbles: true }));
  }
}

interface Open {
  x: number;
  y: number;
  groups: ContextAction[][];
}

/**
 * The app's right-click menu, in place of the webview's own (Reload, Inspect
 * Element). Text fields get Cut/Copy/Paste/Select all, a selection gets Copy, a
 * link gets Open/Copy link, and a row or card gets its own actions (the ones in
 * its ⋯ menu, or what it registered with useContextActions). Nothing to offer:
 * no menu at all. Opens at the pointer, or at the focused element for the
 * Menu key / Shift+F10; Arrow keys move, Escape closes.
 */
export function AppContextMenu() {
  const { t } = useTranslation();
  const [open, setOpen] = useState<Open | null>(null);
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const restoreFocus = useRef<HTMLElement | null>(null);

  useEffect(() => {
    const build = (target: Element | null): ContextAction[][] => {
      const groups: ContextAction[][] = [];
      const edit = editableOf(target);
      if (edit) {
        const sel = selectedIn(edit);
        const ro = isReadOnly(edit);
        const g: ContextAction[] = [];
        if (sel && !ro) g.push({ id: 'cut', label: t('contextMenu.cut'), icon: 'scissors', onSelect: () => { edit.focus(); document.execCommand('cut'); } });
        if (sel) g.push({ id: 'copy', label: t('contextMenu.copy'), icon: 'copy', onSelect: () => void copyText(sel) });
        if (!ro && typeof navigator.clipboard?.readText === 'function') g.push({ id: 'paste', label: t('contextMenu.paste'), icon: 'clipboard', onSelect: () => void pasteInto(edit) });
        g.push({
          id: 'select-all',
          label: t('contextMenu.selectAll'),
          icon: 'selectAll',
          onSelect: () => {
            edit.focus();
            if (edit instanceof HTMLInputElement || edit instanceof HTMLTextAreaElement) edit.select();
            else document.execCommand('selectAll');
          },
        });
        groups.push(g);
      } else {
        const sel = window.getSelection()?.toString() ?? '';
        if (sel.trim()) groups.push([{ id: 'copy', label: t('contextMenu.copy'), icon: 'copy', onSelect: () => void copyText(sel) }]);
      }
      const link = target?.closest<HTMLAnchorElement>('a[href]');
      const href = link?.href ?? '';
      if (/^(https?:|mailto:)/i.test(href)) {
        groups.push([
          { id: 'open-link', label: t('contextMenu.openLink'), icon: 'external', onSelect: () => void envkit.shell.openExternal(href) },
          { id: 'copy-link', label: t('contextMenu.copyLink'), icon: 'link', onSelect: () => void copyText(href) },
        ]);
      }
      const own = contextActionsFor(target);
      // A registered action may start its own group (separatorBefore).
      for (const a of own) {
        const last = groups[groups.length - 1];
        if (a === own[0] || a.separatorBefore || !last) groups.push([a]);
        else last.push(a);
      }
      return groups;
    };

    const show = (x: number, y: number, target: Element | null) => {
      const groups = build(target);
      if (groups.length === 0) return setOpen(null);
      restoreFocus.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      setPos(null);
      setOpen({ x, y, groups });
    };

    const onContext = (e: MouseEvent) => {
      // Never the webview's own menu (Reload, Inspect Element, Back).
      e.preventDefault();
      const target = e.target instanceof Element ? e.target : null;
      // The keyboard's Menu key reports (0,0) or the focused element: place it there.
      if (e.button !== 2 && e.clientX === 0 && e.clientY === 0 && document.activeElement instanceof HTMLElement) {
        const r = document.activeElement.getBoundingClientRect();
        show(r.left + 8, r.bottom, document.activeElement);
        return;
      }
      show(e.clientX, e.clientY, target);
    };
    const onKey = (e: KeyboardEvent) => {
      if (!(e.key === 'F10' && e.shiftKey)) return;
      const el = document.activeElement;
      if (!(el instanceof HTMLElement)) return;
      e.preventDefault();
      const r = el.getBoundingClientRect();
      show(r.left + 8, r.bottom, el);
    };
    document.addEventListener('contextmenu', onContext);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('contextmenu', onContext);
      document.removeEventListener('keydown', onKey);
    };
  }, [t]);

  // Place it at the pointer (start edge at the pointer, as native menus), flipped
  // to stay inside the window.
  useLayoutEffect(() => {
    if (!open) return;
    const list = listRef.current;
    if (!list) return;
    const w = list.offsetWidth;
    const h = list.offsetHeight;
    const rtl = document.documentElement.dir === 'rtl';
    let left = rtl ? open.x - w : open.x;
    if (left + w > window.innerWidth - MARGIN) left = open.x - w;
    if (left < MARGIN) left = Math.min(open.x, window.innerWidth - w - MARGIN);
    let top = open.y;
    if (top + h > window.innerHeight - MARGIN) top = Math.max(MARGIN, open.y - h);
    setPos({ left: Math.max(MARGIN, left), top });
  }, [open]);

  useOpenPopup(open !== null);
  useEffect(() => {
    if (!open) return;
    const close = (refocus: boolean) => {
      setOpen(null);
      if (refocus) restoreFocus.current?.focus({ preventScroll: true });
    };
    const onDown = (e: MouseEvent) => {
      if (!listRef.current?.contains(e.target as Node)) close(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        close(true);
        return;
      }
      if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp' && e.key !== 'Home' && e.key !== 'End') return;
      const items = [...(listRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') ?? [])];
      if (!items.length) return;
      e.preventDefault();
      const i = items.indexOf(document.activeElement as HTMLButtonElement);
      const next = e.key === 'Home' ? 0 : e.key === 'End' ? items.length - 1 : e.key === 'ArrowDown' ? (i + 1) % items.length : (i - 1 + items.length) % items.length;
      items[next].focus();
    };
    const onScroll = (e: Event) => {
      if (!listRef.current?.contains(e.target as Node)) close(false);
    };
    const onBlur = () => close(false);
    document.addEventListener('mousedown', onDown, true);
    document.addEventListener('keydown', onKey, true);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', onBlur);
    window.addEventListener('blur', onBlur);
    return () => {
      document.removeEventListener('mousedown', onDown, true);
      document.removeEventListener('keydown', onKey, true);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', onBlur);
      window.removeEventListener('blur', onBlur);
    };
  }, [open]);

  // Keyboard users land on the first item once it is placed.
  const placed = pos !== null;
  useEffect(() => {
    if (open && placed) listRef.current?.querySelector<HTMLButtonElement>('[role="menuitem"]')?.focus({ preventScroll: true });
  }, [open, placed]);

  const moreBelow = useScrollHint(listRef, open !== null && pos !== null);
  if (!open) return null;
  const style: CSSProperties = pos ? { left: pos.left, top: pos.top } : { left: 0, top: 0, visibility: 'hidden' };
  return createPortal(
    <ul
      ref={listRef}
      role="menu"
      aria-label={t('contextMenu.label')}
      style={{ ...style, zIndex: MENU_Z_INDEX }}
      onContextMenu={(e) => e.preventDefault()}
      className={cn(
        MENU_SURFACE,
        ACTION_MENU_MAX_HEIGHT,
        'min-w-44 max-w-72',
        pos && 'menu-in',
      )}
    >
      {open.groups.map((g, gi) => (
        <li key={gi} role="none" className={cn(gi > 0 && MENU_SEPARATOR)}>
          <ul role="none">
            {g.map((a) => (
              <li key={a.id} role="none">
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setOpen(null);
                    a.onSelect();
                  }}
                  className={cn(MENU_ITEM, a.danger ? MENU_ITEM_DANGER : cn('text-foreground', MENU_ITEM_HOVER))}
                >
                  {a.icon ? <Icon name={a.icon} size={14} className="shrink-0 opacity-75" aria-hidden /> : <span className="w-3.5 shrink-0" aria-hidden />}
                  <span className="truncate">{a.label}</span>
                  {a.isNew && <NewDot title={t('nav.newFeature')} />}
                  {a.shortcut && (
                    <kbd className="ms-auto ps-4 font-sans text-[11px] tracking-wide text-text-muted">
                      <bdi dir="ltr">{a.shortcut}</bdi>
                    </kbd>
                  )}
                </button>
              </li>
            ))}
          </ul>
        </li>
      ))}
      <MenuScrollHint show={moreBelow} />
    </ul>,
    document.body,
  );
}
