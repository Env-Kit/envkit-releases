/**
 * Servers → SSH terminal: where a key or a right-click goes while the terminal has the focus.
 * Pure, so the routing is unit-tested (lib/__tests__/terminal-keys.test.ts); TerminalPane wires it
 * into xterm's custom key handler and the pane's contextmenu listener.
 *
 * The rule is "the shell gets it": readline/emacs keys (Ctrl+A/E/R/W/U/K/L/D/Z/B, Alt+…, arrows,
 * F-keys) reach the remote side, and nothing reaches the app or the webview (no reload on Ctrl+R
 * / F5, no find bar on Ctrl+F, no Ctrl+B file panel). The only exceptions are the terminal's own
 * clipboard/find keys and a short list of tab keys:
 *
 * - copy:  Ctrl+C with a selection, Ctrl+Shift+C, Ctrl+Insert (Cmd+C on a Mac)
 * - paste: Ctrl+V, Ctrl+Shift+V, Shift+Insert (Cmd+V on a Mac)
 * - find:  Ctrl+Shift+F (Cmd+F on a Mac)
 * - clear: Cmd+K on a Mac (Terminal.app / iTerm); Ctrl+K stays readline's kill-line everywhere
 * - snippets: Ctrl+Shift+P (Cmd+Shift+P on a Mac) opens the command snippet picker
 * - broadcast: Ctrl+Shift+B (Cmd+Shift+B on a Mac) turns broadcast input on or off (split panes;
 *          lib/ssh-broadcast.ts). Ctrl+B (no Shift) stays the shell's.
 * - pane:  split panes (paneCommand below): Ctrl+Shift+D / E split right / down, Ctrl+Shift+Arrow
 *          focus the pane that way, Ctrl+Shift+Alt+Arrow resize, Ctrl+Shift+Enter zoom; on a Mac
 *          Cmd+D / Cmd+Shift+D, Cmd+Alt+Arrow, Cmd+Ctrl+Arrow, Cmd+Shift+Enter. Ctrl+Shift+Arrow
 *          no longer reaches the shell (rarely bound; Alt+Arrow, the word jumps, still does).
 * - app:   Ctrl+Tab / Ctrl+Shift+Tab (next/previous tab), Ctrl+Shift+T (sessions),
 *          Ctrl+Shift+W (close the pane / tab), Alt+F4; on a Mac every other Cmd key (the shell
 *          never receives Cmd, so Cmd+B, Cmd+W, Cmd+Q… keep their app/OS meaning).
 *
 * macOS: Control is the terminal's, always (nano's ^X ^O ^W ^K ^U, ^C, readline). Every app
 * action is on Cmd; the only Control key the app keeps is Ctrl+Tab (tab switching, as in Safari
 * and Terminal.app). TerminalPane sends a Mac Control key itself (macControlSequence), from the
 * physical key, instead of leaving it to xterm: WKWebView can report a Control key with a
 * keyCode xterm does not map (a non-Latin input source, a keyCode 229 while an input method is
 * active), and xterm then drops it. Option is Meta (macOptionIsMeta): Option+B / Option+F are
 * the shell's word jumps, as in Terminal.app with "Use Option as Meta key".
 */

import { eventKey } from './key-event';

export type TerminalKeyAction =
  /** Copy the selection (and clear it). */
  | 'copy'
  /** Paste the clipboard into the terminal. */
  | 'paste'
  /** Open the terminal's find bar. */
  | 'find'
  /** Clear the scrollback and the screen (Cmd+K on a Mac). */
  | 'clear'
  /** Open the command snippet picker (Ctrl+Shift+P / Cmd+Shift+P). */
  | 'snippets'
  /** Broadcast input on / off (Ctrl+Shift+B / Cmd+Shift+B). */
  | 'broadcast'
  /** A split-pane command: which one is paneCommand's answer. */
  | 'pane'
  /** Leave it to the app (tab switching, closing the window): not sent to the shell. */
  | 'app'
  /** xterm encodes it and sends it to the shell; nothing else sees it. */
  | 'shell'
  /** No meaning in a terminal: swallowed so the webview default (reload, print…) never runs. */
  | 'block';

export interface TerminalKey {
  key: string;
  ctrlKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
  metaKey: boolean;
}

/**
 * Keys xterm turns into bytes for the shell without modifiers or with Ctrl/Alt. A Ctrl+Shift+
 * letter (Ctrl+Shift+R, Ctrl+Shift+P…) produces nothing in xterm and would fall through to the
 * webview, so it is blocked instead.
 */
export function routeTerminalKey(e: TerminalKey, opts: { mac: boolean; hasSelection: boolean }): TerminalKeyAction {
  const k = e.key.length === 1 ? e.key.toLowerCase() : e.key;
  const pane = paneCommand(e, opts.mac);
  if (pane && pane.kind !== 'close') return 'pane';
  if (opts.mac) {
    if (e.metaKey && !e.ctrlKey && !e.altKey) {
      if (k === 'c' && !e.shiftKey) return 'copy';
      if (k === 'v') return 'paste';
      if (k === 'f' && !e.shiftKey) return 'find';
      if (k === 'k' && !e.shiftKey) return 'clear';
      if (k === 'p' && e.shiftKey) return 'snippets';
      if (k === 'b' && e.shiftKey) return 'broadcast';
      if (k === 'a' && !e.shiftKey) return 'shell'; // xterm's select-all
      return 'app';
    }
    if (e.metaKey) return 'app';
    if (e.ctrlKey && !e.altKey && e.key === 'Tab') return 'app';
    return 'shell';
  }
  // Windows / Linux. The Meta (Windows) key is the OS's.
  if (e.metaKey) return 'app';
  if (e.altKey && !e.ctrlKey && e.key === 'F4') return 'app';
  if (e.ctrlKey && !e.altKey) {
    if (e.key === 'Tab') return 'app';
    if (e.key === 'Insert' && !e.shiftKey) return opts.hasSelection ? 'copy' : 'block';
    if (e.shiftKey) {
      if (k === 'c') return 'copy';
      if (k === 'v') return 'paste';
      if (k === 'f') return 'find';
      if (k === 'p') return 'snippets';
      if (k === 'b') return 'broadcast';
      if (k === 't' || k === 'w') return 'app';
      // Ctrl+Shift+- / Ctrl+Shift+2 (^_ and ^@) are real terminal keys; any other Ctrl+Shift
      // combination means nothing to the shell.
      if (e.key === '_' || e.key === '@') return 'shell';
      return e.key.length === 1 ? 'block' : 'shell';
    }
    if (k === 'c' && opts.hasSelection) return 'copy';
    if (k === 'v') return 'paste';
    return 'shell';
  }
  if (e.shiftKey && !e.ctrlKey && !e.altKey && e.key === 'Insert') return 'paste';
  return 'shell';
}

export type PaneSide = 'left' | 'right' | 'up' | 'down';
export type PaneCommand =
  | { kind: 'split'; dir: 'right' | 'down' }
  | { kind: 'focus'; side: PaneSide }
  | { kind: 'resize'; side: PaneSide }
  | { kind: 'zoom' }
  | { kind: 'close' };

const ARROWS: Record<string, PaneSide> = { ArrowLeft: 'left', ArrowRight: 'right', ArrowUp: 'up', ArrowDown: 'down' };

/**
 * The split-pane shortcut a key is, if any (in the terminal and anywhere else in the section).
 * Sides are what the user sees; a right-to-left window mirrors them for the tree (mirrorSide).
 */
export function paneCommand(e: TerminalKey, mac: boolean): PaneCommand | null {
  const key = eventKey(e);
  const k = key.length === 1 ? key.toLowerCase() : key;
  const arrow = ARROWS[e.key];
  if (mac) {
    if (!e.metaKey) return null;
    if (arrow && e.altKey && !e.ctrlKey && !e.shiftKey) return { kind: 'focus', side: arrow };
    if (arrow && e.ctrlKey && !e.altKey && !e.shiftKey) return { kind: 'resize', side: arrow };
    if (e.ctrlKey || e.altKey) return null;
    if (k === 'd') return { kind: 'split', dir: e.shiftKey ? 'down' : 'right' };
    if (e.shiftKey && e.key === 'Enter') return { kind: 'zoom' };
    if (e.shiftKey && k === 'w') return { kind: 'close' };
    return null;
  }
  if (e.metaKey || !e.ctrlKey || !e.shiftKey) return null;
  if (arrow) return { kind: e.altKey ? 'resize' : 'focus', side: arrow };
  if (e.altKey) return null;
  if (k === 'd') return { kind: 'split', dir: 'right' };
  if (k === 'e') return { kind: 'split', dir: 'down' };
  if (e.key === 'Enter') return { kind: 'zoom' };
  if (k === 'w') return { kind: 'close' };
  return null;
}

/** Broadcast input on / off: Ctrl+Shift+B (Cmd+Shift+B on a Mac), in the terminal and anywhere else in the section. */
export function isBroadcastKey(e: TerminalKey, mac: boolean): boolean {
  if (e.altKey || !e.shiftKey || eventKey(e).toLowerCase() !== 'b') return false;
  return mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
}

/** How a pane shortcut is written in menus and the shortcuts list. */
export function paneShortcutLabel(cmd: 'splitRight' | 'splitDown' | 'focus' | 'resize' | 'zoom' | 'close' | 'broadcast', mac: boolean): string {
  const table = {
    splitRight: ['Ctrl+Shift+D', '⌘D'],
    splitDown: ['Ctrl+Shift+E', '⇧⌘D'],
    focus: ['Ctrl+Shift+Arrow', '⌥⌘Arrow'],
    resize: ['Ctrl+Shift+Alt+Arrow', '⌃⌘Arrow'],
    zoom: ['Ctrl+Shift+Enter', '⇧⌘Enter'],
    close: ['Ctrl+Shift+W', '⇧⌘W'],
    broadcast: ['Ctrl+Shift+B', '⇧⌘B'],
  } as const;
  return table[cmd][mac ? 1 : 0];
}

/** Right-click in the terminal (Windows Terminal / PuTTY): copy a selection, else paste. */
export function terminalRightClick(hasSelection: boolean): 'copy' | 'paste' {
  return hasSelection ? 'copy' : 'paste';
}

/** A link in the terminal opens only with Ctrl+click (Cmd+click on a Mac), so a plain click still selects. */
export function opensTerminalLink(e: { ctrlKey: boolean; metaKey: boolean }, mac: boolean): boolean {
  return mac ? e.metaKey : e.ctrlKey;
}

/** The physical keys a Control chord turns into C0 control bytes, by KeyboardEvent.code. */
const CONTROL_BY_CODE: Record<string, string> = {
  Space: '\x00',
  Digit2: '\x00',
  Digit3: '\x1b',
  BracketLeft: '\x1b',
  Digit4: '\x1c',
  Backslash: '\x1c',
  Digit5: '\x1d',
  BracketRight: '\x1d',
  Digit6: '\x1e',
  Digit7: '\x1f',
  Minus: '\x1f',
  Slash: '\x1f',
  Digit8: '\x7f',
};

/**
 * On a Mac, the bytes a Control chord sends to the shell (Ctrl+X → 0x18, Ctrl+C → 0x03,
 * Ctrl+Space → NUL, Ctrl+[ → ESC…), read from the physical key (`code`) so the keyboard layout
 * or input source can't lose it. null: not a plain Control chord (Cmd or Option held, a key
 * without a control byte); xterm handles it as usual. Shift is allowed only where it is part of
 * the classic chord (Ctrl+Shift+2 = ^@, Ctrl+Shift+- = ^_). Ctrl+Tab is the app's (tab switch).
 */
export function macControlSequence(e: TerminalKey & { code?: string }): string | null {
  if (!e.ctrlKey || e.metaKey || e.altKey) return null;
  const code = e.code ?? '';
  const letter = /^Key([A-Z])$/.exec(code);
  if (letter) return e.shiftKey ? null : String.fromCharCode(letter[1].charCodeAt(0) - 64);
  const seq = CONTROL_BY_CODE[code];
  if (!seq) return null;
  if (e.shiftKey && code !== 'Digit2' && code !== 'Minus') return null;
  return seq;
}

/**
 * The app's command modifier: Cmd on a Mac (Control stays the terminal's there), Ctrl elsewhere.
 * For the Servers section's own keys outside the terminal (Cmd/Ctrl+B file panel, …).
 */
export function appModifier(e: { ctrlKey: boolean; metaKey: boolean }, mac: boolean): boolean {
  return mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
}
