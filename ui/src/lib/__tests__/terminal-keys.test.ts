import { describe, expect, it } from 'vitest';
import { appModifier, isBroadcastKey, macControlSequence, opensTerminalLink, paneCommand, paneShortcutLabel, routeTerminalKey, terminalRightClick, type TerminalKey } from '../terminal-keys';

const key = (k: string, mods: Partial<Omit<TerminalKey, 'key'>> = {}): TerminalKey => ({ key: k, ctrlKey: false, shiftKey: false, altKey: false, metaKey: false, ...mods });
const win = (e: TerminalKey, hasSelection = false) => routeTerminalKey(e, { mac: false, hasSelection });
const mac = (e: TerminalKey, hasSelection = false) => routeTerminalKey(e, { mac: true, hasSelection });

describe('routeTerminalKey (Windows / Linux)', () => {
  it('sends the readline/emacs Ctrl keys to the shell', () => {
    for (const k of ['a', 'e', 'r', 'w', 'u', 'k', 'l', 'd', 'z', 'b', 'f', 'p', 'n', 't']) expect(win(key(k, { ctrlKey: true }))).toBe('shell');
  });

  it('Ctrl+C copies a selection, otherwise it is the interrupt', () => {
    expect(win(key('c', { ctrlKey: true }), true)).toBe('copy');
    expect(win(key('c', { ctrlKey: true }), false)).toBe('shell');
  });

  it('Ctrl+Shift+C copies, Ctrl+V / Ctrl+Shift+V / Shift+Insert paste', () => {
    expect(win(key('C', { ctrlKey: true, shiftKey: true }))).toBe('copy');
    expect(win(key('v', { ctrlKey: true }))).toBe('paste');
    expect(win(key('V', { ctrlKey: true, shiftKey: true }))).toBe('paste');
    expect(win(key('Insert', { shiftKey: true }))).toBe('paste');
    expect(win(key('Insert', { ctrlKey: true }), true)).toBe('copy');
    expect(win(key('Insert', { ctrlKey: true }), false)).toBe('block');
  });

  it('Ctrl+Shift+F finds; Ctrl+F stays the shell key', () => {
    expect(win(key('F', { ctrlKey: true, shiftKey: true }))).toBe('find');
    expect(win(key('f', { ctrlKey: true }))).toBe('shell');
  });

  it('keeps only the documented tab keys for the app', () => {
    expect(win(key('Tab', { ctrlKey: true }))).toBe('app');
    expect(win(key('Tab', { ctrlKey: true, shiftKey: true }))).toBe('app');
    expect(win(key('T', { ctrlKey: true, shiftKey: true }))).toBe('app');
    expect(win(key('W', { ctrlKey: true, shiftKey: true }))).toBe('app');
    expect(win(key('F4', { altKey: true }))).toBe('app');
  });

  it('blocks Ctrl+Shift letters the shell has no use for (no webview hard reload)', () => {
    expect(win(key('R', { ctrlKey: true, shiftKey: true }))).toBe('block');
    expect(win(key('I', { ctrlKey: true, shiftKey: true }))).toBe('block');
  });

  it('Ctrl+Shift+P opens the snippet picker; Ctrl+P stays the shell key', () => {
    expect(win(key('P', { ctrlKey: true, shiftKey: true }))).toBe('snippets');
    expect(win(key('p', { ctrlKey: true }))).toBe('shell');
    expect(win(key('P', { ctrlKey: true, shiftKey: true, altKey: true }))).toBe('shell');
    // Other Ctrl+Shift letters are still blocked (no webview hard reload).
    expect(win(key('R', { ctrlKey: true, shiftKey: true }))).toBe('block');
  });

  it('keeps ^_ and ^@ and shifted special keys for the shell', () => {
    expect(win(key('_', { ctrlKey: true, shiftKey: true }))).toBe('shell');
    expect(win(key('@', { ctrlKey: true, shiftKey: true }))).toBe('shell');
    expect(win(key('Home', { ctrlKey: true, shiftKey: true }))).toBe('shell');
    // Ctrl+Shift+Arrow moves between split panes now (the shell keeps Ctrl+Arrow and Alt+Arrow).
    expect(win(key('ArrowLeft', { ctrlKey: true, shiftKey: true }))).toBe('pane');
  });

  it('sends Alt combos, arrows and F-keys (F5 included) to the shell', () => {
    expect(win(key('1', { altKey: true }))).toBe('shell');
    expect(win(key('b', { altKey: true }))).toBe('shell');
    expect(win(key('.', { altKey: true }))).toBe('shell');
    expect(win(key('ArrowLeft', { ctrlKey: true }))).toBe('shell');
    expect(win(key('ArrowUp'))).toBe('shell');
    expect(win(key('F5'))).toBe('shell');
    expect(win(key('F11'))).toBe('shell');
    expect(win(key('Escape'))).toBe('shell');
  });

  it('AltGr (Ctrl+Alt) characters reach the shell', () => {
    expect(win(key('@', { ctrlKey: true, altKey: true }))).toBe('shell');
    expect(win(key('V', { ctrlKey: true, altKey: true, shiftKey: true }))).toBe('shell');
  });

  it('leaves the Windows key to the OS', () => {
    expect(win(key('d', { metaKey: true }))).toBe('app');
  });
});

describe('routeTerminalKey (macOS)', () => {
  it('Cmd+C copies, Cmd+V pastes, Cmd+F finds, Cmd+A selects all in xterm', () => {
    expect(mac(key('c', { metaKey: true }), true)).toBe('copy');
    expect(mac(key('v', { metaKey: true }))).toBe('paste');
    expect(mac(key('f', { metaKey: true }))).toBe('find');
    expect(mac(key('a', { metaKey: true }))).toBe('shell');
  });

  it('Cmd+K clears (Terminal.app / iTerm); Ctrl+K stays kill-line', () => {
    expect(mac(key('k', { metaKey: true }))).toBe('clear');
    expect(mac(key('K', { metaKey: true, shiftKey: true }))).toBe('app');
    expect(mac(key('k', { ctrlKey: true }))).toBe('shell');
    expect(win(key('k', { ctrlKey: true }))).toBe('shell');
  });

  it('Cmd+[ / Cmd+] / Cmd+R / Cmd+, / Cmd+Q stay the app\'s (back, forward, refresh, settings, quit)', () => {
    for (const k of ['[', ']', 'r', ',', 'q', 'w', 'm', 'h']) expect(mac(key(k, { metaKey: true }))).toBe('app');
  });

  it('Ctrl keys (Ctrl+C, Ctrl+V, Ctrl+R…) all go to the shell', () => {
    for (const k of ['c', 'v', 'r', 'a', 'e', 'w', 'u', 'k', 'l', 'd', 'z']) expect(mac(key(k, { ctrlKey: true }), true)).toBe('shell');
  });

  it('Cmd+Shift+P opens the snippet picker; Cmd+P stays the app\'s', () => {
    expect(mac(key('p', { metaKey: true, shiftKey: true }))).toBe('snippets');
    expect(mac(key('p', { metaKey: true }))).toBe('app');
    expect(mac(key('p', { ctrlKey: true }))).toBe('shell');
  });

  it('other Cmd keys and Ctrl+Tab stay the app\'s', () => {
    expect(mac(key('b', { metaKey: true }))).toBe('app');
    expect(mac(key('q', { metaKey: true }))).toBe('app');
    expect(mac(key('W', { metaKey: true, shiftKey: true }))).toBe('app');
    expect(mac(key('Tab', { ctrlKey: true }))).toBe('app');
  });

  it('Option combos are Meta for the shell', () => {
    expect(mac(key('b', { altKey: true }))).toBe('shell');
  });
});

describe('terminalRightClick', () => {
  it('copies a selection, pastes otherwise', () => {
    expect(terminalRightClick(true)).toBe('copy');
    expect(terminalRightClick(false)).toBe('paste');
  });
});

describe('opensTerminalLink', () => {
  it('needs Ctrl (Cmd on a Mac); a plain click never opens', () => {
    expect(opensTerminalLink({ ctrlKey: true, metaKey: false }, false)).toBe(true);
    expect(opensTerminalLink({ ctrlKey: false, metaKey: false }, false)).toBe(false);
    expect(opensTerminalLink({ ctrlKey: false, metaKey: true }, false)).toBe(false);
    expect(opensTerminalLink({ ctrlKey: false, metaKey: true }, true)).toBe(true);
    expect(opensTerminalLink({ ctrlKey: true, metaKey: false }, true)).toBe(false);
  });
});

describe('split pane keys', () => {
  const pw = (e: TerminalKey) => paneCommand(e, false);
  const pm = (e: TerminalKey) => paneCommand(e, true);

  it('Windows / Linux: Ctrl+Shift+D / E split, arrows focus, Alt+arrows resize, Enter zooms, W closes', () => {
    expect(pw(key('D', { ctrlKey: true, shiftKey: true }))).toEqual({ kind: 'split', dir: 'right' });
    expect(pw(key('E', { ctrlKey: true, shiftKey: true }))).toEqual({ kind: 'split', dir: 'down' });
    expect(pw(key('ArrowLeft', { ctrlKey: true, shiftKey: true }))).toEqual({ kind: 'focus', side: 'left' });
    expect(pw(key('ArrowDown', { ctrlKey: true, shiftKey: true, altKey: true }))).toEqual({ kind: 'resize', side: 'down' });
    expect(pw(key('Enter', { ctrlKey: true, shiftKey: true }))).toEqual({ kind: 'zoom' });
    expect(pw(key('W', { ctrlKey: true, shiftKey: true }))).toEqual({ kind: 'close' });
    for (const k of ['D', 'E', 'ArrowUp', 'Enter']) expect(win(key(k, { ctrlKey: true, shiftKey: true }))).toBe('pane');
    expect(win(key('ArrowRight', { ctrlKey: true, shiftKey: true, altKey: true }))).toBe('pane');
    // Close stays the app's (the section's own key listener closes the focused pane).
    expect(win(key('W', { ctrlKey: true, shiftKey: true }))).toBe('app');
  });

  it('Windows / Linux: the shell keeps Ctrl+D, Ctrl+E, Ctrl+Arrow, Alt+Arrow and Enter', () => {
    expect(win(key('d', { ctrlKey: true }))).toBe('shell');
    expect(win(key('e', { ctrlKey: true }))).toBe('shell');
    expect(win(key('ArrowLeft', { ctrlKey: true }))).toBe('shell');
    expect(win(key('ArrowLeft', { altKey: true }))).toBe('shell');
    expect(win(key('Enter', { ctrlKey: true }))).toBe('shell');
    expect(pw(key('d', { ctrlKey: true }))).toBeNull();
    expect(pw(key('D', { ctrlKey: true, shiftKey: true, altKey: true }))).toBeNull();
  });

  it('macOS: Cmd+D / Cmd+Shift+D split, Cmd+Alt+Arrow focus, Cmd+Ctrl+Arrow resize, Cmd+Shift+Enter zoom', () => {
    expect(pm(key('d', { metaKey: true }))).toEqual({ kind: 'split', dir: 'right' });
    expect(pm(key('D', { metaKey: true, shiftKey: true }))).toEqual({ kind: 'split', dir: 'down' });
    expect(pm(key('ArrowRight', { metaKey: true, altKey: true }))).toEqual({ kind: 'focus', side: 'right' });
    expect(pm(key('ArrowUp', { metaKey: true, ctrlKey: true }))).toEqual({ kind: 'resize', side: 'up' });
    expect(pm(key('Enter', { metaKey: true, shiftKey: true }))).toEqual({ kind: 'zoom' });
    expect(pm(key('W', { metaKey: true, shiftKey: true }))).toEqual({ kind: 'close' });
    for (const e of [key('d', { metaKey: true }), key('ArrowRight', { metaKey: true, altKey: true }), key('ArrowUp', { metaKey: true, ctrlKey: true })]) expect(mac(e)).toBe('pane');
    // Ctrl+D (EOF) and Option+Arrow (word jumps) stay the shell's on a Mac.
    expect(mac(key('d', { ctrlKey: true }))).toBe('shell');
    expect(mac(key('ArrowLeft', { altKey: true }))).toBe('shell');
    expect(pm(key('d', { ctrlKey: true }))).toBeNull();
  });

  it('never takes the snippets, find, copy, paste or clear keys', () => {
    expect(win(key('P', { ctrlKey: true, shiftKey: true }))).toBe('snippets');
    expect(mac(key('P', { metaKey: true, shiftKey: true }))).toBe('snippets');
    expect(mac(key('k', { metaKey: true }))).toBe('clear');
    expect(win(key('F', { ctrlKey: true, shiftKey: true }))).toBe('find');
    expect(win(key('C', { ctrlKey: true, shiftKey: true }))).toBe('copy');
    expect(win(key('V', { ctrlKey: true, shiftKey: true }))).toBe('paste');
    expect(win(key('T', { ctrlKey: true, shiftKey: true }))).toBe('app');
    for (const k of ['P', 'F', 'C', 'V', 'T']) expect(pw(key(k, { ctrlKey: true, shiftKey: true }))).toBeNull();
    for (const k of ['k', 'c', 'v', 'f']) expect(pm(key(k, { metaKey: true }))).toBeNull();
  });

  it('labels the shortcuts per platform', () => {
    expect(paneShortcutLabel('splitRight', false)).toBe('Ctrl+Shift+D');
    expect(paneShortcutLabel('splitDown', true)).toBe('⇧⌘D');
  });
});

describe('broadcast input key', () => {
  it('Ctrl+Shift+B toggles it on Windows / Linux; Ctrl+B and Alt+B stay with the shell', () => {
    expect(win(key('B', { ctrlKey: true, shiftKey: true }))).toBe('broadcast');
    expect(win(key('b', { ctrlKey: true }))).toBe('shell');
    expect(win(key('b', { altKey: true }))).toBe('shell');
    expect(win(key('B', { ctrlKey: true, shiftKey: true, altKey: true }))).toBe('shell');
    expect(isBroadcastKey(key('B', { ctrlKey: true, shiftKey: true }), false)).toBe(true);
    expect(isBroadcastKey(key('b', { ctrlKey: true }), false)).toBe(false);
    expect(isBroadcastKey(key('B', { metaKey: true, shiftKey: true }), false)).toBe(false);
  });

  it('Cmd+Shift+B on a Mac; Cmd+B stays with the app, Ctrl+B with the shell', () => {
    expect(mac(key('b', { metaKey: true, shiftKey: true }))).toBe('broadcast');
    expect(mac(key('b', { metaKey: true }))).toBe('app');
    expect(mac(key('b', { ctrlKey: true }))).toBe('shell');
    expect(isBroadcastKey(key('b', { metaKey: true, shiftKey: true }), true)).toBe(true);
    expect(isBroadcastKey(key('b', { ctrlKey: true, shiftKey: true }), true)).toBe(false);
  });

  it('clashes with no split-pane key, snippets, find, copy or paste', () => {
    for (const m of [false, true]) {
      const k = m ? key('b', { metaKey: true, shiftKey: true }) : key('B', { ctrlKey: true, shiftKey: true });
      expect(paneCommand(k, m)).toBeNull();
    }
    for (const k of ['P', 'F', 'C', 'V', 'D', 'E', 'W', 'T']) expect(isBroadcastKey(key(k, { ctrlKey: true, shiftKey: true }), false)).toBe(false);
    expect(paneShortcutLabel('broadcast', false)).toBe('Ctrl+Shift+B');
    expect(paneShortcutLabel('broadcast', true)).toBe('⇧⌘B');
  });
});

// nano's bottom bar: ^G Help, ^X Exit, ^O Write Out, ^W Where Is, ^K Cut, ^U Paste, ^T Execute,
// ^C Location, ^_ Go To Line, ^R Read File, ^\ Replace, ^J Justify. On a Mac, Control is the
// terminal's: every one of them must reach the shell (the 1.0.12-test.6 report: none did).
const NANO = ['g', 'x', 'o', 'w', 'k', 'u', 't', 'c', 'r', 'j', 'y', 'v', 'a', 'e', 'l', 'd', 'z', 'b', 'f', 'p', 'n'];
const ctrlCode = (letter: string, mods: Partial<Omit<TerminalKey, 'key'>> = {}) => ({ ...key(letter, { ctrlKey: true, ...mods }), code: `Key${letter.toUpperCase()}` });

describe("macOS: Control is the terminal's", () => {
  it('routes every nano / readline Control key to the shell, with or without a selection', () => {
    for (const k of NANO) {
      expect(mac(key(k, { ctrlKey: true }))).toBe('shell');
      expect(mac(key(k, { ctrlKey: true }), true)).toBe('shell');
    }
  });

  it('sends the control byte of each nano key from the physical key', () => {
    expect(macControlSequence(ctrlCode('x'))).toBe('\x18');
    expect(macControlSequence(ctrlCode('o'))).toBe('\x0f');
    expect(macControlSequence(ctrlCode('w'))).toBe('\x17');
    expect(macControlSequence(ctrlCode('k'))).toBe('\x0b');
    expect(macControlSequence(ctrlCode('u'))).toBe('\x15');
    expect(macControlSequence(ctrlCode('c'))).toBe('\x03');
    expect(macControlSequence(ctrlCode('g'))).toBe('\x07');
    for (const k of NANO) expect(macControlSequence(ctrlCode(k))).toBe(String.fromCharCode(k.toUpperCase().charCodeAt(0) - 64));
  });

  it('reads the physical key, not the character (a non-Latin input source)', () => {
    // Arabic layout: the X key types "ء"; Control+that key is still ^X.
    expect(macControlSequence({ ...key('ء', { ctrlKey: true }), code: 'KeyX' })).toBe('\x18');
  });

  it('maps the punctuation chords: ^_ ^@ ^[ ^\ ^] and Ctrl+Space', () => {
    expect(macControlSequence({ ...key('-', { ctrlKey: true }), code: 'Minus' })).toBe('\x1f');
    expect(macControlSequence({ ...key('_', { ctrlKey: true, shiftKey: true }), code: 'Minus' })).toBe('\x1f');
    expect(macControlSequence({ ...key('@', { ctrlKey: true, shiftKey: true }), code: 'Digit2' })).toBe('\x00');
    expect(macControlSequence({ ...key(' ', { ctrlKey: true }), code: 'Space' })).toBe('\x00');
    expect(macControlSequence({ ...key('[', { ctrlKey: true }), code: 'BracketLeft' })).toBe('\x1b');
    expect(macControlSequence({ ...key('\\', { ctrlKey: true }), code: 'Backslash' })).toBe('\x1c');
    expect(macControlSequence({ ...key(']', { ctrlKey: true }), code: 'BracketRight' })).toBe('\x1d');
  });

  it('leaves Cmd, Option and Ctrl+Shift+letter chords to xterm / the app', () => {
    expect(macControlSequence(ctrlCode('x', { metaKey: true }))).toBeNull();
    expect(macControlSequence(ctrlCode('x', { altKey: true }))).toBeNull();
    expect(macControlSequence(ctrlCode('x', { shiftKey: true }))).toBeNull();
    expect(macControlSequence({ ...key('x'), code: 'KeyX' })).toBeNull();
    expect(macControlSequence({ ...key('Tab', { ctrlKey: true }), code: 'Tab' })).toBeNull();
    expect(macControlSequence({ ...key('ArrowLeft', { ctrlKey: true }), code: 'ArrowLeft' })).toBeNull();
  });

  it('keeps every app action on Cmd: Cmd+C / V copy and paste, Cmd+K clears, Cmd+D splits', () => {
    expect(mac(key('c', { metaKey: true }))).toBe('copy');
    expect(mac(key('v', { metaKey: true }))).toBe('paste');
    expect(mac(key('k', { metaKey: true }))).toBe('clear');
    expect(mac(key('d', { metaKey: true }))).toBe('pane');
    expect(mac(key('b', { metaKey: true, shiftKey: true }))).toBe('broadcast');
    expect(mac(key('w', { metaKey: true }))).toBe('app');
    expect(paneCommand(key('d', { ctrlKey: true }), true)).toBeNull();
    expect(paneCommand(key('w', { ctrlKey: true, shiftKey: true }), true)).toBeNull();
  });

  it('Option is Meta: Option+B / Option+F (word jumps) reach the shell', () => {
    expect(mac(key('∫', { altKey: true }))).toBe('shell');
    expect(mac(key('ƒ', { altKey: true }))).toBe('shell');
    expect(mac(key('ArrowLeft', { altKey: true }))).toBe('shell');
  });
});

describe("Windows / Linux: plain Ctrl stays the shell's", () => {
  it("routes nano's keys to the shell (Ctrl+V pastes and Ctrl+C copies a selection, as before)", () => {
    for (const k of NANO.filter((x) => x !== 'v')) expect(win(key(k, { ctrlKey: true }))).toBe('shell');
    expect(win(key('c', { ctrlKey: true }), true)).toBe('copy');
  });
});

describe('appModifier', () => {
  it('is Cmd on a Mac and Ctrl elsewhere', () => {
    expect(appModifier({ ctrlKey: false, metaKey: true }, true)).toBe(true);
    expect(appModifier({ ctrlKey: true, metaKey: false }, true)).toBe(false);
    expect(appModifier({ ctrlKey: true, metaKey: false }, false)).toBe(true);
    expect(appModifier({ ctrlKey: false, metaKey: true }, false)).toBe(false);
  });
});
