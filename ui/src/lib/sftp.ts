/**
 * Servers → SSH, the SFTP panel's file-manager logic (pure, testable): the selection as in
 * Finder / Explorer (click, Ctrl/Cmd toggle, Shift range, select all, arrows, rubber band,
 * type-to-find), the keyboard shortcuts with their per-platform labels, and the Permissions
 * dialog's mode <-> checkbox sync.
 */

import { eventKey } from './key-event';

// ── selection ────────────────────────────────────────────────────────────────────────────

export interface Selection {
  /** The selected names. */
  items: ReadonlySet<string>;
  /** Where a Shift range starts (the last plain or toggled click). */
  anchor: string | null;
  /** The row with the keyboard focus. */
  focus: string | null;
}

export const EMPTY_SELECTION: Selection = { items: new Set(), anchor: null, focus: null };

const range = (names: readonly string[], a: string | null, b: string): string[] => {
  const j = names.indexOf(b);
  const i = a === null ? -1 : names.indexOf(a);
  if (j < 0) return [];
  if (i < 0) return [b];
  return names.slice(Math.min(i, j), Math.max(i, j) + 1);
};

/**
 * A click on `name` (`names` = the rows in their visible order). `toggle` = Ctrl (Windows) or
 * Cmd (macOS); `extend` = Shift. Shift selects anchor..name (added to the rest with toggle too).
 */
export function clickSelect(sel: Selection, names: readonly string[], name: string, mods: { toggle?: boolean; extend?: boolean } = {}): Selection {
  if (mods.extend) {
    const r = range(names, sel.anchor ?? name, name);
    const items = new Set(mods.toggle ? [...sel.items, ...r] : r);
    return { items, anchor: sel.anchor ?? name, focus: name };
  }
  if (mods.toggle) {
    const items = new Set(sel.items);
    if (items.has(name)) items.delete(name);
    else items.add(name);
    return { items, anchor: name, focus: name };
  }
  return { items: new Set([name]), anchor: name, focus: name };
}

export function selectAll(names: readonly string[], sel: Selection = EMPTY_SELECTION): Selection {
  return { items: new Set(names), anchor: sel.anchor ?? names[0] ?? null, focus: sel.focus ?? names[0] ?? null };
}

/** Selection only of the given names (e.g. a new file after creating it). */
export function selectOnly(...names: string[]): Selection {
  return { items: new Set(names), anchor: names[0] ?? null, focus: names[names.length - 1] ?? null };
}

/** Drops what is no longer listed (after a reload or a filter). */
export function pruneSelection(sel: Selection, names: readonly string[]): Selection {
  const has = new Set(names);
  const items = [...sel.items].filter((n) => has.has(n));
  if (items.length === sel.items.size && (sel.anchor === null || has.has(sel.anchor)) && (sel.focus === null || has.has(sel.focus))) return sel;
  return { items: new Set(items), anchor: sel.anchor !== null && has.has(sel.anchor) ? sel.anchor : null, focus: sel.focus !== null && has.has(sel.focus) ? sel.focus : null };
}

export type FocusMove = 'up' | 'down' | 'home' | 'end' | 'pageUp' | 'pageDown';

/** Arrow keys / Home / End / PageUp / PageDown: the focus moves and selects (`extend` = Shift: a range from the anchor). */
export function moveFocus(sel: Selection, names: readonly string[], move: FocusMove, extend = false, page = 10): Selection {
  if (names.length === 0) return sel;
  const cur = sel.focus === null ? -1 : names.indexOf(sel.focus);
  const last = names.length - 1;
  let next: number;
  switch (move) {
    case 'up':
      next = cur < 0 ? last : Math.max(0, cur - 1);
      break;
    case 'down':
      next = cur < 0 ? 0 : Math.min(last, cur + 1);
      break;
    case 'home':
      next = 0;
      break;
    case 'end':
      next = last;
      break;
    case 'pageUp':
      next = Math.max(0, (cur < 0 ? 0 : cur) - page);
      break;
    case 'pageDown':
      next = Math.min(last, (cur < 0 ? 0 : cur) + page);
      break;
  }
  const name = names[next];
  if (extend) return { items: new Set(range(names, sel.anchor ?? sel.focus ?? name, name)), anchor: sel.anchor ?? sel.focus ?? name, focus: name };
  return { items: new Set([name]), anchor: name, focus: name };
}

export interface Box {
  top: number;
  bottom: number;
  left: number;
  right: number;
}

/** The rubber band from two points (any direction). */
export function bandBox(x1: number, y1: number, x2: number, y2: number): Box {
  return { left: Math.min(x1, x2), right: Math.max(x1, x2), top: Math.min(y1, y2), bottom: Math.max(y1, y2) };
}

/** The rows a rubber band touches (rows and band in the same coordinates); with `base` (Ctrl/Cmd held) added to what was selected. */
export function bandSelect(rows: readonly { name: string; box: Box }[], band: Box, base?: ReadonlySet<string>): Set<string> {
  const out = new Set(base ?? []);
  for (const r of rows) {
    if (r.box.bottom > band.top && r.box.top < band.bottom && r.box.right > band.left && r.box.left < band.right) out.add(r.name);
  }
  return out;
}

/**
 * Type-to-find: the first name after `from` (wrapping) that starts with `typed`, case-insensitive.
 * A single letter typed again moves on to the next match; a longer prefix stays on a match.
 */
export function typeAhead(names: readonly string[], typed: string, from: string | null): string | null {
  const q = typed.toLocaleLowerCase();
  if (!q || names.length === 0) return null;
  const cur = from === null ? -1 : names.indexOf(from);
  const start = q.length === 1 ? cur + 1 : Math.max(0, cur);
  for (let k = 0; k < names.length; k++) {
    const n = names[(start + k) % names.length];
    if (n.toLocaleLowerCase().startsWith(q)) return n;
  }
  return null;
}

// ── shortcuts ────────────────────────────────────────────────────────────────────────────

export type SftpCommand =
  | 'open'
  | 'parent'
  | 'rename'
  | 'delete'
  | 'copy'
  | 'cut'
  | 'paste'
  | 'copyPath'
  | 'newFolder'
  | 'newFile'
  | 'refresh'
  | 'find'
  | 'search'
  | 'duplicate'
  | 'selectAll'
  | 'clear'
  | 'quickLook'
  | 'permissions';

export interface KeyLike {
  key: string;
  /** The physical key (`KeyC`): a shortcut letter on a non-Latin layout or with Option on a Mac. */
  code?: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  shiftKey?: boolean;
  altKey?: boolean;
}

/**
 * The command a key press means in the file panel (`mac`: Cmd is the modifier; elsewhere Ctrl).
 * Arrows/Home/End are focus moves (`focusMoveFor`); letters without a modifier are type-to-find.
 */
export function commandFor(e: KeyLike, mac: boolean): SftpCommand | null {
  const mod = mac ? !!e.metaKey && !e.ctrlKey : !!e.ctrlKey && !e.metaKey;
  const plain = !e.ctrlKey && !e.metaKey && !e.altKey;
  const key = eventKey(e);
  const latin = key.length === 1 && /[a-z]/i.test(key);
  const k = latin ? key.toLowerCase() : e.code && /^Key[A-Z]$/.test(e.code) && !plain ? e.code.slice(3).toLowerCase() : key;
  if (plain && !e.shiftKey) {
    switch (k) {
      case 'Enter':
        return 'open';
      case 'Backspace':
        return 'parent';
      case 'F2':
        return 'rename';
      case 'Delete':
        return 'delete';
      case 'F5':
        return 'refresh';
      case 'Escape':
        return 'clear';
      case ' ':
        return 'quickLook';
    }
  }
  if (e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
    if (k === 'ArrowUp') return 'parent';
    if (!mac && k === 'Enter') return 'permissions';
  }
  if (!mod) return null;
  if (e.altKey) return mac && !e.shiftKey && k === 'c' ? 'copyPath' : null;
  if (e.shiftKey) {
    if (k === 'n') return 'newFolder';
    if (k === 'f') return 'search';
    if (!mac && k === 'c') return 'copyPath';
    return null;
  }
  switch (k) {
    case 'c':
      return 'copy';
    case 'x':
      return 'cut';
    case 'v':
      return 'paste';
    case 'n':
      return 'newFile';
    case 'r':
      return 'refresh';
    case 'f':
      return 'find';
    case 'd':
      return 'duplicate';
    case 'a':
      return 'selectAll';
    case 'Backspace':
      return mac ? 'delete' : null;
    case 'ArrowUp':
      return mac ? 'parent' : null;
    case 'ArrowDown':
      return mac ? 'open' : null;
    case 'i':
      return mac ? 'permissions' : null;
  }
  return null;
}

/** Arrow keys and friends: where the focus goes (Shift extends the selection). */
export function focusMoveFor(e: KeyLike): FocusMove | null {
  if (e.ctrlKey || e.metaKey || e.altKey) return null;
  switch (e.key) {
    case 'ArrowUp':
      return 'up';
    case 'ArrowDown':
      return 'down';
    case 'Home':
      return 'home';
    case 'End':
      return 'end';
    case 'PageUp':
      return 'pageUp';
    case 'PageDown':
      return 'pageDown';
  }
  return null;
}

/** A key that types into type-to-find (one printable character, no Ctrl/Cmd/Alt). */
export function isTypeAhead(e: KeyLike): boolean {
  return eventKey(e).length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey && e.key !== ' ';
}

const LABELS: Record<SftpCommand, { mac: string; win: string }> = {
  open: { mac: '↩', win: 'Enter' },
  parent: { mac: '⌘↑', win: 'Alt+↑' },
  rename: { mac: 'F2', win: 'F2' },
  delete: { mac: '⌘⌫', win: 'Del' },
  copy: { mac: '⌘C', win: 'Ctrl+C' },
  cut: { mac: '⌘X', win: 'Ctrl+X' },
  paste: { mac: '⌘V', win: 'Ctrl+V' },
  copyPath: { mac: '⌥⌘C', win: 'Ctrl+Shift+C' },
  newFolder: { mac: '⇧⌘N', win: 'Ctrl+Shift+N' },
  newFile: { mac: '⌘N', win: 'Ctrl+N' },
  refresh: { mac: '⌘R', win: 'F5' },
  find: { mac: '⌘F', win: 'Ctrl+F' },
  search: { mac: '⇧⌘F', win: 'Ctrl+Shift+F' },
  duplicate: { mac: '⌘D', win: 'Ctrl+D' },
  selectAll: { mac: '⌘A', win: 'Ctrl+A' },
  clear: { mac: 'Esc', win: 'Esc' },
  quickLook: { mac: 'Space', win: 'Space' },
  permissions: { mac: '⌘I', win: 'Alt+Enter' },
};

/** How the menu shows a command's shortcut on this platform. */
export function shortcutLabel(cmd: SftpCommand, mac: boolean): string {
  return mac ? LABELS[cmd].mac : LABELS[cmd].win;
}

// ── permissions ──────────────────────────────────────────────────────────────────────────

/** One checkbox: true / false, or null when the picked items differ (left as each one is). */
export type Bit = boolean | null;

/** owner r w x, group r w x, others r w x. */
export const BIT_VALUES = [0o400, 0o200, 0o100, 0o040, 0o020, 0o010, 0o004, 0o002, 0o001] as const;

export function modeToBits(mode: number): boolean[] {
  return BIT_VALUES.map((b) => (mode & b) !== 0);
}

/** The nine checkboxes of several modes: a bit set on some and not others is null. */
export function commonBits(modes: readonly number[]): Bit[] {
  if (modes.length === 0) return BIT_VALUES.map(() => false);
  return BIT_VALUES.map((b) => {
    const on = modes.filter((m) => (m & b) !== 0).length;
    return on === modes.length ? true : on === 0 ? false : null;
  });
}

/** A mode from the checkboxes: a null bit keeps `orig`'s, as do the special bits (setuid, setgid, sticky) unless `special` is given. */
export function applyBits(orig: number, bits: readonly Bit[], special: number | null = null): number {
  let m = special === null ? orig & 0o7000 : special & 0o7000;
  BIT_VALUES.forEach((b, i) => {
    const v = bits[i];
    if (v === true || (v === null && (orig & b) !== 0)) m |= b;
  });
  return m;
}

/** "755" (three digits; four when setuid/setgid/sticky are set). */
export function formatOctal(mode: number): string {
  const s = (mode & 0o7777).toString(8);
  return mode & 0o7000 ? s.padStart(4, '0') : s.padStart(3, '0');
}

/** "755" / "0755" / "2775" → the mode, else null. */
export function parseOctal(s: string): number | null {
  const t = s.trim();
  if (!/^[0-7]{3,4}$/.test(t)) return null;
  return parseInt(t, 8);
}

/** What the octal field shows for the checkboxes: empty while any of them is mixed. */
export function octalOf(bits: readonly Bit[], special: number): string {
  if (bits.some((b) => b === null)) return '';
  return formatOctal(applyBits(0, bits, special));
}

export const PERM_PRESETS = [0o644, 0o755, 0o600, 0o700, 0o775] as const;

/**
 * The calls that apply the checkboxes to items whose modes differ: one per distinct current mode
 * (a mixed bit stays as each item has it). [{mode, paths}], items without a known mode dropped.
 */
export function chmodGroups(items: readonly { path: string; perm: number | null }[], bits: readonly Bit[], special: number | null): { mode: number; paths: string[] }[] {
  const by = new Map<number, string[]>();
  for (const it of items) {
    if (typeof it.perm !== 'number') continue;
    const m = applyBits(it.perm & 0o7777, bits, special);
    by.set(m, [...(by.get(m) ?? []), it.path]);
  }
  return [...by.entries()].map(([mode, paths]) => ({ mode, paths }));
}

// ── drag state: when a highlight must go ─────────────────────────────────────────────────

/**
 * A Finder / Explorer drag over the panel: whether this event ends its highlight. The window's
 * `ek-native-drag-end` (the bridge: the drag left the window, was cancelled or dropped), a drop,
 * a dragend, and a dragleave whose next element (`related`) is outside the zone (null: it left
 * the window) all do; a dragleave into a child of the zone does not.
 */
export function nativeDragEnds(type: string, inZone: boolean | null): boolean {
  if (type === 'ek-native-drag-end' || type === 'drop' || type === 'dragend') return true;
  if (type === 'dragleave') return inZone !== true;
  return false;
}

/**
 * The panel's own drag (moving rows, the rubber band): what an event does to it. A release
 * drops (onto the folder under the pointer, or nowhere); a cancelled pointer, a lost capture,
 * Escape, the window losing the focus or going hidden cancel it.
 */
export function internalDragEnd(ev: { type: string; key?: string; hidden?: boolean }): 'drop' | 'cancel' | null {
  switch (ev.type) {
    case 'pointerup':
      return 'drop';
    case 'pointercancel':
    case 'lostpointercapture':
    case 'blur':
      return 'cancel';
    case 'keydown':
      return ev.key === 'Escape' ? 'cancel' : null;
    case 'visibilitychange':
      return ev.hidden ? 'cancel' : null;
    default:
      return null;
  }
}

// ── after a transfer or an operation: what changed in the folder shown ────────────────────

/**
 * The rows of folder `here` that remote paths landed under: the file itself when it is right in
 * `here`, else the folder of `here` it is inside (a folder upload, or one into a subfolder).
 * Paths elsewhere are left out. Unique, in first-seen order.
 */
export function landedNames(here: string | null, paths: readonly string[]): string[] {
  if (!here) return [];
  const base = here === '/' ? '/' : `${here.replace(/\/+$/, '')}/`;
  const out: string[] = [];
  for (const p of paths) {
    if (!p.startsWith(base) || p.length <= base.length) continue;
    const name = p.slice(base.length).split('/')[0];
    if (name && !out.includes(name)) out.push(name);
  }
  return out;
}

/** Uploads that finished since `before`: the remote paths of transfers now `done` that weren't. */
export function finishedUploads(before: ReadonlyMap<string, string>, now: readonly { id: string; direction: string; state: string; remote: string }[]): string[] {
  return now.filter((x) => x.direction === 'up' && x.state === 'done' && before.get(x.id) !== 'done').map((x) => x.remote);
}
