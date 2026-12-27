// The SFTP panel as a file manager (lib/sftp.ts): selection, rubber band, type-to-find, the
// shortcut map with its labels, and the Permissions dialog's mode <-> checkbox sync.
import { describe, expect, it } from 'vitest';
import {
  applyBits,
  bandBox,
  bandSelect,
  chmodGroups,
  clickSelect,
  commandFor,
  commonBits,
  EMPTY_SELECTION,
  focusMoveFor,
  formatOctal,
  isTypeAhead,
  modeToBits,
  moveFocus,
  octalOf,
  parseOctal,
  pruneSelection,
  selectAll,
  shortcutLabel,
  typeAhead,
  type Selection,
} from '../sftp';

const names = ['app', 'config', 'public', 'artisan', 'composer.json', 'README.md'];
const items = (s: Selection) => [...s.items].sort();

describe('selection', () => {
  it('a click selects one, Ctrl/Cmd toggles, Shift selects a range from the anchor', () => {
    let s = clickSelect(EMPTY_SELECTION, names, 'config');
    expect(items(s)).toEqual(['config']);
    s = clickSelect(s, names, 'artisan', { toggle: true });
    expect(items(s)).toEqual(['artisan', 'config']);
    expect(s.anchor).toBe('artisan');
    s = clickSelect(s, names, 'artisan', { toggle: true });
    expect(items(s)).toEqual(['config']);
    // Range from the anchor (artisan, the last toggled), replacing the rest.
    s = clickSelect(clickSelect(EMPTY_SELECTION, names, 'public'), names, 'README.md', { extend: true });
    expect(items(s)).toEqual(['README.md', 'artisan', 'composer.json', 'public']);
    // Backwards, and the anchor stays.
    s = clickSelect(s, names, 'app', { extend: true });
    expect(items(s)).toEqual(['app', 'config', 'public']);
    expect(s.anchor).toBe('public');
    expect(s.focus).toBe('app');
    // Shift + Ctrl adds the range to what was selected.
    const base = clickSelect(EMPTY_SELECTION, names, 'README.md');
    const add = clickSelect({ ...base, anchor: 'app' }, names, 'config', { extend: true, toggle: true });
    expect(items(add)).toEqual(['README.md', 'app', 'config']);
    // A plain click after all that: just one.
    expect(items(clickSelect(add, names, 'public'))).toEqual(['public']);
  });

  it('selects all, and drops names that are gone after a reload', () => {
    const all = selectAll(names);
    expect(all.items.size).toBe(names.length);
    const pruned = pruneSelection({ ...all, focus: 'artisan', anchor: 'app' }, ['app', 'config']);
    expect(items(pruned)).toEqual(['app', 'config']);
    expect(pruned.focus).toBeNull();
    expect(pruned.anchor).toBe('app');
    const same = clickSelect(EMPTY_SELECTION, names, 'app');
    expect(pruneSelection(same, names)).toBe(same);
  });

  it('arrow keys move the focus, Shift extends, Home/End/PageUp/PageDown jump', () => {
    let s = moveFocus(EMPTY_SELECTION, names, 'down');
    expect(s.focus).toBe('app');
    s = moveFocus(s, names, 'down');
    expect(items(s)).toEqual(['config']);
    s = moveFocus(s, names, 'down', true);
    s = moveFocus(s, names, 'down', true);
    expect(items(s)).toEqual(['artisan', 'config', 'public']);
    expect(s.anchor).toBe('config');
    s = moveFocus(s, names, 'end', true);
    expect(s.items.size).toBe(5);
    expect(moveFocus(s, names, 'home').focus).toBe('app');
    expect(moveFocus(s, names, 'up').focus).toBe('composer.json');
    expect(moveFocus(EMPTY_SELECTION, names, 'up').focus).toBe('README.md');
    expect(moveFocus(clickSelect(EMPTY_SELECTION, names, 'app'), names, 'pageDown', false, 3).focus).toBe('artisan');
    expect(moveFocus(clickSelect(EMPTY_SELECTION, names, 'app'), names, 'pageUp').focus).toBe('app');
    expect(moveFocus(EMPTY_SELECTION, [], 'down')).toBe(EMPTY_SELECTION);
  });

  it('the rubber band selects the rows it touches, in any direction, added with Ctrl/Cmd', () => {
    const rows = names.map((name, i) => ({ name, box: { top: i * 32, bottom: i * 32 + 32, left: 0, right: 300 } }));
    // Dragged upwards from inside row 3 to inside row 1.
    const band = bandBox(200, 3 * 32 + 10, 40, 32 + 5);
    expect(band).toEqual({ left: 40, right: 200, top: 37, bottom: 106 });
    expect([...bandSelect(rows, band)]).toEqual(['config', 'public', 'artisan']);
    // Touching an edge exactly is not touching.
    expect([...bandSelect(rows, bandBox(0, 64, 10, 64))]).toEqual([]);
    expect([...bandSelect(rows, bandBox(0, 63, 10, 65))]).toEqual(['config', 'public']);
    // Right of the rows: nothing.
    expect(bandSelect(rows, bandBox(310, 0, 400, 200)).size).toBe(0);
    expect([...bandSelect(rows, bandBox(0, 0, 5, 5), new Set(['README.md']))].sort()).toEqual(['README.md', 'app']);
  });

  it('type-to-find jumps to the next name starting with what was typed', () => {
    expect(typeAhead(names, 'c', null)).toBe('config');
    expect(typeAhead(names, 'c', 'config')).toBe('composer.json');
    expect(typeAhead(names, 'c', 'composer.json')).toBe('config');
    expect(typeAhead(names, 'co', 'config')).toBe('config');
    expect(typeAhead(names, 'com', 'config')).toBe('composer.json');
    expect(typeAhead(names, 'R', null)).toBe('README.md');
    expect(typeAhead(names, 'zz', null)).toBeNull();
  });
});

describe('shortcuts', () => {
  const k = (key: string, m: { ctrl?: boolean; meta?: boolean; shift?: boolean; alt?: boolean } = {}) => ({ key, ctrlKey: m.ctrl, metaKey: m.meta, shiftKey: m.shift, altKey: m.alt });

  it('maps Explorer keys on Windows and Linux', () => {
    const w = (key: string, m?: Parameters<typeof k>[1]) => commandFor(k(key, m), false);
    expect(w('Enter')).toBe('open');
    expect(w('Backspace')).toBe('parent');
    expect(w('ArrowUp', { alt: true })).toBe('parent');
    expect(w('F2')).toBe('rename');
    expect(w('Delete')).toBe('delete');
    expect(w('c', { ctrl: true })).toBe('copy');
    expect(w('C', { ctrl: true })).toBe('copy');
    expect(w('x', { ctrl: true })).toBe('cut');
    expect(w('v', { ctrl: true })).toBe('paste');
    expect(w('N', { ctrl: true, shift: true })).toBe('newFolder');
    expect(w('n', { ctrl: true })).toBe('newFile');
    expect(w('r', { ctrl: true })).toBe('refresh');
    expect(w('F5')).toBe('refresh');
    expect(w('f', { ctrl: true })).toBe('find');
    expect(w('d', { ctrl: true })).toBe('duplicate');
    expect(w('a', { ctrl: true })).toBe('selectAll');
    expect(w('Escape')).toBe('clear');
    expect(w(' ')).toBe('quickLook');
    expect(w('C', { ctrl: true, shift: true })).toBe('copyPath');
    expect(w('Enter', { alt: true })).toBe('permissions');
    // Cmd means nothing here, nor do plain letters.
    expect(w('c', { meta: true })).toBeNull();
    expect(w('a')).toBeNull();
    expect(w('Backspace', { ctrl: true })).toBeNull();
    // An Arabic layout: Ctrl+C types ؤ, the key is still C.
    expect(commandFor({ key: 'ؤ', code: 'KeyC', ctrlKey: true }, false)).toBe('copy');
    expect(commandFor({ key: 'ؤ', code: 'KeyC' }, false)).toBeNull();
  });

  it('maps Finder keys on macOS (Cmd, not Ctrl)', () => {
    const m = (key: string, mods?: Parameters<typeof k>[1]) => commandFor(k(key, mods), true);
    expect(m('c', { meta: true })).toBe('copy');
    expect(m('c', { ctrl: true })).toBeNull();
    expect(m('Backspace', { meta: true })).toBe('delete');
    expect(m('Delete')).toBe('delete');
    expect(m('Backspace')).toBe('parent');
    expect(m('ArrowUp', { meta: true })).toBe('parent');
    expect(m('ArrowDown', { meta: true })).toBe('open');
    expect(m('n', { meta: true, shift: true })).toBe('newFolder');
    expect(m('c', { meta: true, alt: true })).toBe('copyPath');
    expect(m('i', { meta: true })).toBe('permissions');
    expect(m('r', { meta: true })).toBe('refresh');
    // Option changes the character (⌥⌘C types ç); the physical key still counts.
    expect(commandFor({ key: 'ç', code: 'KeyC', metaKey: true, altKey: true }, true)).toBe('copyPath');
  });

  it('arrows move the focus; letters type to find', () => {
    expect(focusMoveFor(k('ArrowDown'))).toBe('down');
    expect(focusMoveFor(k('ArrowUp', { shift: true }))).toBe('up');
    expect(focusMoveFor(k('Home'))).toBe('home');
    expect(focusMoveFor(k('ArrowUp', { alt: true }))).toBeNull();
    expect(isTypeAhead(k('a'))).toBe(true);
    expect(isTypeAhead(k('A', { shift: true }))).toBe(true);
    expect(isTypeAhead(k('a', { ctrl: true }))).toBe(false);
    expect(isTypeAhead(k(' '))).toBe(false);
    expect(isTypeAhead(k('Enter'))).toBe(false);
  });

  it('labels each shortcut for the platform', () => {
    expect(shortcutLabel('copy', false)).toBe('Ctrl+C');
    expect(shortcutLabel('copy', true)).toBe('⌘C');
    expect(shortcutLabel('delete', false)).toBe('Del');
    expect(shortcutLabel('delete', true)).toBe('⌘⌫');
    expect(shortcutLabel('newFolder', true)).toBe('⇧⌘N');
    expect(shortcutLabel('refresh', false)).toBe('F5');
    // Every label names a key the map answers to.
    for (const [cmd, ev] of [
      ['copy', k('c', { ctrl: true })],
      ['delete', k('Delete')],
      ['newFolder', k('n', { ctrl: true, shift: true })],
      ['permissions', k('Enter', { alt: true })],
      ['copyPath', k('c', { ctrl: true, shift: true })],
    ] as const) {
      expect(commandFor(ev, false)).toBe(cmd);
    }
  });
});

describe('permissions', () => {
  it('turns a mode into the nine boxes and back, octal both ways', () => {
    expect(modeToBits(0o754)).toEqual([true, true, true, true, false, true, true, false, false]);
    expect(applyBits(0, modeToBits(0o640))).toBe(0o640);
    expect(formatOctal(0o755)).toBe('755');
    expect(formatOctal(0o644)).toBe('644');
    expect(formatOctal(0o2775)).toBe('2775');
    expect(formatOctal(0o7)).toBe('007');
    expect(parseOctal('755')).toBe(0o755);
    expect(parseOctal('0644')).toBe(0o644);
    expect(parseOctal('4755')).toBe(0o4755);
    expect(parseOctal('789')).toBeNull();
    expect(parseOctal('75')).toBeNull();
    expect(parseOctal('77777')).toBeNull();
    for (const m of [0o600, 0o644, 0o700, 0o755, 0o775, 0o777, 0o000]) expect(parseOctal(octalOf(modeToBits(m), 0))).toBe(m);
  });

  it('keeps setuid/setgid/sticky unless they are typed', () => {
    expect(applyBits(0o2775, modeToBits(0o755))).toBe(0o2755);
    expect(applyBits(0o2775, modeToBits(0o755), 0)).toBe(0o755);
    expect(octalOf(modeToBits(0o755), 0o1000)).toBe('1755');
  });

  it('shows boxes that differ between items as mixed, and leaves them as each item has them', () => {
    const bits = commonBits([0o644, 0o664, 0o640]);
    expect(bits).toEqual([true, true, false, true, null, false, null, false, false]);
    expect(octalOf(bits, 0)).toBe('');
    // Owner execute on for all: one call per distinct result.
    const next = bits.slice();
    next[2] = true;
    const groups = chmodGroups(
      [
        { path: '/a', perm: 0o644 },
        { path: '/b', perm: 0o664 },
        { path: '/c', perm: 0o640 },
        { path: '/d', perm: 0o644 },
        { path: '/e', perm: null },
      ],
      next,
      null,
    );
    expect(groups).toEqual([
      { mode: 0o744, paths: ['/a', '/d'] },
      { mode: 0o764, paths: ['/b'] },
      { mode: 0o740, paths: ['/c'] },
    ]);
    expect(commonBits([])).toEqual(Array(9).fill(false));
  });
});
