import { describe, expect, it } from 'vitest';
import {
  displayOrder,
  filterEntries,
  groupEntries,
  nextCardIndex,
  normalizeSearch,
  type CardRect,
  type PickerEntry,
} from '../new-project-picker';

// The order Sites.tsx builds them in (the old dropdown's order).
const ALL: PickerEntry[] = [
  { id: 'laravel', label: 'Laravel', desc: 'Fresh Laravel app via Composer' },
  { id: 'laravelRust', label: 'Laravel (Rust)', desc: 'Laravel for Rust: Axum, Inertia + React' },
  { id: 'laravelGo', label: 'Laravel (Go)', desc: 'Laravel for Go: Inertia + React' },
  { id: 'wordpress', label: 'WordPress', desc: 'WordPress with its database ready' },
  { id: 'codeigniter', label: 'CodeIgniter', desc: 'CodeIgniter 4 with .env and database ready' },
  { id: 'bedrock', label: 'Bedrock', desc: 'Roots Bedrock (Composer WordPress)' },
  { id: 'blueprint', label: 'From blueprint', desc: 'Create a site from a saved zip template' },
  { id: 'node', label: 'Node', desc: 'Node project with a dev server' },
  { id: 'empty', label: 'Empty', desc: 'Blank folder with a starter index.php' },
  { id: 'proxy', label: 'Proxy', desc: 'Point a .test host at a local port' },
];
const ids = (list: { id: string }[]) => list.map((e) => e.id);

describe('groupEntries / displayOrder', () => {
  it('groups PHP, Rust & Go, JavaScript, Other in that order, keeping entry order', () => {
    expect(groupEntries(ALL).map((g) => [g.group, ids(g.entries)])).toEqual([
      ['php', ['laravel', 'wordpress', 'codeigniter', 'bedrock']],
      ['rustGo', ['laravelRust', 'laravelGo']],
      ['javascript', ['node']],
      ['other', ['blueprint', 'empty', 'proxy']],
    ]);
    expect(ids(displayOrder(ALL))).toEqual([
      'laravel', 'wordpress', 'codeigniter', 'bedrock', 'laravelRust', 'laravelGo', 'node', 'blueprint', 'empty', 'proxy',
    ]);
  });

  it('leaves out a group with no entries (Laravel for Rust/Go absent on the classic app)', () => {
    const classic = ALL.filter((e) => e.id !== 'laravelRust' && e.id !== 'laravelGo');
    expect(groupEntries(classic).map((g) => g.group)).toEqual(['php', 'javascript', 'other']);
  });
});

describe('filterEntries', () => {
  it('keeps everything for an empty or blank query', () => {
    expect(filterEntries(ALL, '')).toHaveLength(ALL.length);
    expect(filterEntries(ALL, '   ')).toHaveLength(ALL.length);
  });

  it('matches label and description, case-insensitively', () => {
    expect(ids(filterEntries(ALL, 'WORDP'))).toEqual(['wordpress', 'bedrock']);
    expect(ids(filterEntries(ALL, 'zip'))).toEqual(['blueprint']);
  });

  it('matches English keywords whatever the UI language', () => {
    expect(ids(filterEntries(ALL, 'next'))).toEqual(['node']);
    expect(ids(filterEntries(ALL, 'docker'))).toEqual(['proxy']);
    expect(ids(filterEntries(ALL, 'golang'))).toEqual(['laravelGo']);
  });

  it('needs every word to match', () => {
    expect(ids(filterEntries(ALL, 'laravel rust'))).toEqual(['laravelRust']);
    expect(filterEntries(ALL, 'laravel nothing-like-this')).toEqual([]);
  });

  it('matches the translated group name', () => {
    const label = (g: string) => (g === 'javascript' ? 'جافاسكربت' : '');
    expect(ids(filterEntries(ALL, 'جافا', label))).toEqual(['node']);
  });

  it('ignores accents', () => {
    expect(normalizeSearch('  Café ')).toBe('cafe');
    const es: PickerEntry[] = [{ id: 'empty', label: 'Vacío', desc: 'Carpeta en blanco' }];
    expect(ids(filterEntries(es, 'vacio'))).toEqual(['empty']);
  });
});

describe('nextCardIndex', () => {
  // The picker's column layout: PHP = 4 cards in column 0; Rust & Go = 2 cards
  // then (after a heading) JavaScript = 1 card in column 1; Other = 3 in column 2.
  // Cards are 200 wide, 60 tall, 8 apart; a heading takes 24.
  const at = (col: number, top: number): CardRect => ({ left: col * 210, top, width: 200, height: 60 });
  const rects = [
    at(0, 24), at(0, 92), at(0, 160), at(0, 228), // 0-3 PHP
    at(1, 24), at(1, 92), at(1, 200), // 4-5 Rust & Go, 6 JavaScript
    at(2, 24), at(2, 92), at(2, 160), // 7-9 Other
  ];
  const mirrored = rects.map((r) => ({ ...r, left: 620 - r.left - r.width + 200 }));

  it('Up/Down stay in the column, across the heading between two groups', () => {
    expect(nextCardIndex(rects, 0, 'ArrowDown')).toBe(1);
    expect(nextCardIndex(rects, 5, 'ArrowDown')).toBe(6);
    expect(nextCardIndex(rects, 6, 'ArrowUp')).toBe(5);
  });

  it('Down at the bottom of a column stays; Up at the top goes back to search (-1)', () => {
    expect(nextCardIndex(rects, 3, 'ArrowDown')).toBe(3);
    expect(nextCardIndex(rects, 6, 'ArrowDown')).toBe(6);
    expect(nextCardIndex(rects, 7, 'ArrowUp')).toBe(-1);
  });

  it('Left/Right go to the lined-up card in the next column, and stop at the edges', () => {
    expect(nextCardIndex(rects, 0, 'ArrowRight')).toBe(4);
    expect(nextCardIndex(rects, 4, 'ArrowRight')).toBe(7);
    expect(nextCardIndex(rects, 3, 'ArrowRight')).toBe(6);
    expect(nextCardIndex(rects, 6, 'ArrowLeft')).toBe(3);
    expect(nextCardIndex(rects, 0, 'ArrowLeft')).toBe(0);
    expect(nextCardIndex(rects, 9, 'ArrowRight')).toBe(9);
  });

  it('follows the mirrored RTL layout: Left moves to the next column', () => {
    expect(nextCardIndex(mirrored, 0, 'ArrowLeft')).toBe(4);
    expect(nextCardIndex(mirrored, 4, 'ArrowRight')).toBe(0);
  });

  it('Home/End jump to the ends; nothing focused enters at the first card', () => {
    expect(nextCardIndex(rects, 3, 'Home')).toBe(0);
    expect(nextCardIndex(rects, 0, 'End')).toBe(9);
    expect(nextCardIndex(rects, -1, 'ArrowDown')).toBe(0);
    expect(nextCardIndex([], 0, 'ArrowDown')).toBe(-1);
  });
});
