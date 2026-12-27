/**
 * App-wide keyboard shortcuts (the main window), Mac and Windows/Linux:
 *
 * |          | macOS | Windows / Linux |
 * |----------|-------|-----------------|
 * | back     | ⌘[    | Alt+←           |
 * | forward  | ⌘]    | Alt+→           |
 * | find     | ⌘F    | Ctrl+F          | focuses the page's (or open dialog's) search box
 * | refresh  | ⌘R    | F5, Ctrl+R      | re-reads the app's data, never a page reload
 *
 * On a Mac the menu bar (desktop/src/app_menu.rs) has the same items; WKWebView gives a key
 * to the menu only when the page did not handle it, so nothing runs twice. Pure, so the routing
 * is unit-tested (lib/__tests__/app-shortcuts.test.ts); Layout wires it (useAppShortcuts).
 *
 * A key another handler already took (defaultPrevented: the SSH terminal, the SFTP panel, a
 * CodeMirror editor's own search) is left alone.
 */

import { eventKey } from './key-event';

export type AppShortcut = 'back' | 'forward' | 'find' | 'refresh';

export interface ShortcutKey {
  key: string;
  code?: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
}

export interface ShortcutContext {
  mac: boolean;
  /** The focus is in a code editor (CodeMirror) or the terminal: their keys win. */
  inEditor?: boolean;
  /** A modal dialog is open: no page navigation behind it. */
  dialogOpen?: boolean;
}

export function routeAppShortcut(e: ShortcutKey, ctx: ShortcutContext): AppShortcut | null {
  const key = eventKey(e);
  const k = key.length === 1 ? key.toLowerCase() : key;
  let action: AppShortcut | null = null;
  if (ctx.mac) {
    // Cmd alone (Cmd+Shift+[ is the browsers' previous tab: not ours).
    if (!e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return null;
    if (k === '[' || e.code === 'BracketLeft') action = 'back';
    else if (k === ']' || e.code === 'BracketRight') action = 'forward';
    else if (k === 'f') action = 'find';
    else if (k === 'r') action = 'refresh';
  } else {
    if (e.metaKey) return null;
    const plain = !e.ctrlKey && !e.altKey && !e.shiftKey;
    const ctrl = e.ctrlKey && !e.altKey && !e.shiftKey;
    const alt = e.altKey && !e.ctrlKey && !e.shiftKey;
    if (alt && e.key === 'ArrowLeft') action = 'back';
    else if (alt && e.key === 'ArrowRight') action = 'forward';
    else if (ctrl && k === 'f') action = 'find';
    else if ((plain && e.key === 'F5') || (ctrl && k === 'r')) action = 'refresh';
  }
  if (!action) return null;
  if (ctx.inEditor && action !== 'refresh') return null;
  if (ctx.dialogOpen && (action === 'back' || action === 'forward')) return null;
  return action;
}

/** "⌘F" on a Mac, "Ctrl+F" elsewhere; `shift` gives "⇧⌘F" / "Ctrl+Shift+F". For titles and hints. */
export function shortcutLabel(key: string, mac: boolean, opts: { shift?: boolean } = {}): string {
  const k = key.length === 1 ? key.toUpperCase() : key;
  if (mac) return `${opts.shift ? '⇧' : ''}⌘${k}`;
  return `Ctrl+${opts.shift ? 'Shift+' : ''}${k}`;
}

const EDITOR_SELECTOR = '.cm-editor, .xterm, [contenteditable="true"], [contenteditable=""]';
const SEARCH_SELECTOR = 'input[type="search"], [data-page-search]';

/** The focus is in a code editor or the terminal (their own keys win). */
export function inEditor(target: EventTarget | null): boolean {
  return target instanceof Element && !!target.closest(EDITOR_SELECTOR);
}

/** The open modal dialog, if any (the last one is on top). */
export function openDialog(doc: Document = document): Element | null {
  const all = doc.querySelectorAll('[role="dialog"][aria-modal="true"], [role="alertdialog"][aria-modal="true"]');
  return all.length ? all[all.length - 1] : null;
}

function visible(el: Element): boolean {
  if (el instanceof HTMLInputElement && (el.disabled || el.type === 'hidden')) return false;
  return el.getClientRects().length > 0;
}

/**
 * Cmd/Ctrl+F: focus and select the search box of the open dialog, else of the page. Returns
 * false when there is none (the key then keeps its default).
 */
export function focusPageSearch(doc: Document = document): boolean {
  const scope: ParentNode = openDialog(doc) ?? doc;
  const box = Array.from(scope.querySelectorAll<HTMLElement>(SEARCH_SELECTOR)).find(visible);
  if (!box) return false;
  box.focus();
  if (box instanceof HTMLInputElement) box.select();
  return true;
}

/**
 * Edit → Paste and Match Style (⌥⇧⌘V): the clipboard's text, typed into the focused field.
 * Every field in the app takes plain text anyway; this is the menu item doing its job.
 */
export async function pastePlainText(read: () => Promise<string>, doc: Document = document): Promise<void> {
  const el = doc.activeElement;
  const editable = el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || (el instanceof HTMLElement && el.isContentEditable);
  if (!editable) return;
  const text = await read().catch(() => '');
  if (text) doc.execCommand('insertText', false, text);
}
