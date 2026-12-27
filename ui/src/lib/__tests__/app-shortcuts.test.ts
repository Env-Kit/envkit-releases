import { describe, expect, it } from 'vitest';
import { routeAppShortcut, shortcutLabel, type ShortcutKey } from '../app-shortcuts';

const key = (k: string, mods: Partial<Omit<ShortcutKey, 'key'>> = {}): ShortcutKey => ({ key: k, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, ...mods });
const mac = (e: ShortcutKey, ctx: { inEditor?: boolean; dialogOpen?: boolean } = {}) => routeAppShortcut(e, { mac: true, ...ctx });
const win = (e: ShortcutKey, ctx: { inEditor?: boolean; dialogOpen?: boolean } = {}) => routeAppShortcut(e, { mac: false, ...ctx });

describe('routeAppShortcut (macOS)', () => {
  it('Cmd+[ / Cmd+] / Cmd+F / Cmd+R', () => {
    expect(mac(key('[', { metaKey: true }))).toBe('back');
    expect(mac(key(']', { metaKey: true }))).toBe('forward');
    expect(mac(key('f', { metaKey: true }))).toBe('find');
    expect(mac(key('r', { metaKey: true }))).toBe('refresh');
    // A layout where [ is typed with Option: the physical key counts.
    expect(mac(key('5', { metaKey: true, code: 'BracketLeft' }))).toBe('back');
  });

  it('leaves Ctrl, Cmd+Shift and other Cmd keys alone (the menu and the text fields own them)', () => {
    expect(mac(key('f', { ctrlKey: true }))).toBeNull();
    expect(mac(key('r', { ctrlKey: true }))).toBeNull();
    expect(mac(key('[', { metaKey: true, shiftKey: true }))).toBeNull();
    for (const k of ['c', 'v', 'x', 'a', 'z', 'q', 'w', ',', 'k', 'n']) expect(mac(key(k, { metaKey: true }))).toBeNull();
    expect(mac(key('F5'))).toBeNull();
    expect(mac(key('ArrowLeft', { altKey: true }))).toBeNull();
  });

  it('a code editor or the terminal keeps Cmd+[ / Cmd+] / Cmd+F; refresh still works', () => {
    expect(mac(key('[', { metaKey: true }), { inEditor: true })).toBeNull();
    expect(mac(key('f', { metaKey: true }), { inEditor: true })).toBeNull();
    expect(mac(key('r', { metaKey: true }), { inEditor: true })).toBe('refresh');
  });

  it('no page navigation behind an open dialog; find goes to the dialog', () => {
    expect(mac(key('[', { metaKey: true }), { dialogOpen: true })).toBeNull();
    expect(mac(key('f', { metaKey: true }), { dialogOpen: true })).toBe('find');
  });
});

describe('routeAppShortcut (Windows / Linux)', () => {
  it('Alt+← / Alt+→ / Ctrl+F / F5 / Ctrl+R', () => {
    expect(win(key('ArrowLeft', { altKey: true }))).toBe('back');
    expect(win(key('ArrowRight', { altKey: true }))).toBe('forward');
    expect(win(key('f', { ctrlKey: true }))).toBe('find');
    expect(win(key('F', { ctrlKey: true }))).toBe('find');
    expect(win(key('F5'))).toBe('refresh');
    expect(win(key('r', { ctrlKey: true }))).toBe('refresh');
  });

  it('Cmd (the Windows key) and other combinations are not ours', () => {
    expect(win(key('f', { metaKey: true }))).toBeNull();
    expect(win(key('[', { metaKey: true }))).toBeNull();
    expect(win(key('f', { ctrlKey: true, shiftKey: true }))).toBeNull();
    expect(win(key('ArrowLeft'))).toBeNull();
    expect(win(key('ArrowLeft', { ctrlKey: true }))).toBeNull();
    expect(win(key('F5', { ctrlKey: true }))).toBeNull();
    for (const k of ['c', 'v', 'x', 'a', 'z', 's', 'k']) expect(win(key(k, { ctrlKey: true }))).toBeNull();
  });

  it('an editor keeps Alt+arrows and Ctrl+F', () => {
    expect(win(key('ArrowLeft', { altKey: true }), { inEditor: true })).toBeNull();
    expect(win(key('f', { ctrlKey: true }), { inEditor: true })).toBeNull();
    expect(win(key('F5'), { inEditor: true })).toBe('refresh');
  });
});

describe('shortcutLabel', () => {
  it('⌘ on a Mac, Ctrl+ elsewhere', () => {
    expect(shortcutLabel('f', true)).toBe('⌘F');
    expect(shortcutLabel('f', false)).toBe('Ctrl+F');
    expect(shortcutLabel('q', true, { shift: true })).toBe('⇧⌘Q');
    expect(shortcutLabel('q', false, { shift: true })).toBe('Ctrl+Shift+Q');
  });
});
