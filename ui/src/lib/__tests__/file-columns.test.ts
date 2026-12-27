// The file list's columns (lib/file-columns.ts): order, widths, shown columns, the sort, and
// what is kept in localStorage per surface (Files vs the Servers SFTP panel).
import { beforeEach, describe, expect, it } from 'vitest';
import {
  autoFitWidth,
  COLUMN_DEFS,
  columnWidth,
  defaultColumns,
  dropBefore,
  gridTemplate,
  loadColumns,
  minRowWidth,
  moveColumn,
  moveColumnBy,
  nextColumnSort,
  normalizeColumns,
  resetColumns,
  resizeColumnBy,
  resizeEdge,
  saveColumns,
  setColumnWidth,
  toggleColumn,
  visibleColumns,
} from '../file-columns';
import { sortFiles } from '../files';
import type { FilesEntry } from '@shared/files';

const mem = new Map<string, string>();
beforeEach(() => {
  mem.clear();
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: { getItem: (k: string) => mem.get(k) ?? null, setItem: (k: string, v: string) => void mem.set(k, String(v)), removeItem: (k: string) => void mem.delete(k) },
  });
});

describe('defaults and visibility', () => {
  it('shows Name, Size and Modified; Type, Permissions and Owner are off', () => {
    const d = defaultColumns();
    expect(visibleColumns(d)).toEqual(['name', 'size', 'mtime']);
    expect(gridTemplate(d)).toBe(`minmax(${COLUMN_DEFS.name.width}px, 1fr) ${COLUMN_DEFS.size.width}px ${COLUMN_DEFS.mtime.width}px`);
  });

  it('turns columns on and off, never Name, and drops a sort on a hidden column', () => {
    let p = toggleColumn(defaultColumns(), 'perm');
    expect(visibleColumns(p)).toEqual(['name', 'size', 'mtime', 'perm']);
    expect(toggleColumn(p, 'name')).toBe(p);
    p = { ...p, sort: { key: 'perm', desc: true } };
    p = toggleColumn(p, 'perm');
    expect(visibleColumns(p)).not.toContain('perm');
    expect(p.sort).toEqual({ key: 'name', desc: false });
  });

  it('Reset columns puts order, shown columns and widths back but keeps a shown sort', () => {
    let p = moveColumn(toggleColumn(defaultColumns(), 'owner'), 'mtime', 'name');
    p = setColumnWidth(p, 'size', 200);
    p = { ...p, sort: { key: 'size', desc: true } };
    const r = resetColumns(p);
    expect(r.order).toEqual(defaultColumns().order);
    expect(r.hidden).toEqual(defaultColumns().hidden);
    expect(r.widths).toEqual({});
    expect(r.sort).toEqual({ key: 'size', desc: true });
    expect(resetColumns({ ...p, sort: { key: 'owner', desc: false } }).sort.key).toBe('name');
  });
});

describe('reordering', () => {
  it('moves a column before another or to the end', () => {
    const d = defaultColumns();
    expect(visibleColumns(moveColumn(d, 'mtime', 'name'))).toEqual(['mtime', 'name', 'size']);
    expect(visibleColumns(moveColumn(d, 'name', null))).toEqual(['size', 'mtime', 'name']);
    expect(moveColumn(d, 'size', 'mtime')).toBe(d);
  });

  it('moves one place among the shown columns from the keyboard (hidden ones are skipped)', () => {
    const d = defaultColumns();
    expect(visibleColumns(moveColumnBy(d, 'mtime', -1))).toEqual(['name', 'mtime', 'size']);
    expect(visibleColumns(moveColumnBy(d, 'size', 1))).toEqual(['name', 'mtime', 'size']);
    expect(moveColumnBy(d, 'name', -1)).toBe(d);
    expect(moveColumnBy(d, 'mtime', 1)).toBe(d);
  });

  it('finds where a dragged header lands, left to right and right to left', () => {
    const cells = [
      { id: 'name' as const, left: 0, right: 200 },
      { id: 'size' as const, left: 200, right: 280 },
      { id: 'mtime' as const, left: 280, right: 400 },
    ];
    expect(dropBefore(cells, 50, false)).toBe('name');
    expect(dropBefore(cells, 250, false)).toBe('mtime');
    expect(dropBefore(cells, 390, false)).toBeNull();
    // RTL: the first column is on the right.
    const rtl = [
      { id: 'name' as const, left: 200, right: 400 },
      { id: 'size' as const, left: 120, right: 200 },
      { id: 'mtime' as const, left: 0, right: 120 },
    ];
    expect(dropBefore(rtl, 390, true)).toBe('name');
    expect(dropBefore(rtl, 150, true)).toBe('mtime');
    expect(dropBefore(rtl, 10, true)).toBeNull();
  });
});

describe('resizing', () => {
  it('clamps widths to each column’s minimum and maximum', () => {
    const d = defaultColumns();
    expect(columnWidth(setColumnWidth(d, 'size', 10), 'size')).toBe(COLUMN_DEFS.size.min);
    expect(columnWidth(setColumnWidth(d, 'size', 9999), 'size')).toBe(COLUMN_DEFS.size.max);
    expect(columnWidth(resizeColumnBy(d, 'mtime', 16), 'mtime')).toBe(COLUMN_DEFS.mtime.width + 16);
  });

  it('right of Name, the two neighbours trade width so the edge follows the pointer', () => {
    const d = defaultColumns();
    const r = resizeEdge(d, 'size', 20);
    expect(columnWidth(r, 'size')).toBe(COLUMN_DEFS.size.width + 20);
    expect(columnWidth(r, 'mtime')).toBe(COLUMN_DEFS.mtime.width - 20);
    // Name's edge: the next column gives way (Name fills the rest).
    const n = resizeEdge(d, 'name', 30);
    expect(columnWidth(n, 'size')).toBe(COLUMN_DEFS.size.width - 30);
    expect(columnWidth(n, 'name')).toBe(COLUMN_DEFS.name.width);
    // Never below the neighbour's minimum.
    const far = resizeEdge(d, 'size', 1000);
    expect(columnWidth(far, 'mtime')).toBe(COLUMN_DEFS.mtime.min);
    expect(columnWidth(far, 'size')).toBe(COLUMN_DEFS.size.width + (COLUMN_DEFS.mtime.width - COLUMN_DEFS.mtime.min));
  });

  it('left of Name, the column before the edge grows', () => {
    const p = moveColumn(defaultColumns(), 'size', 'name');
    const r = resizeEdge(p, 'size', 24);
    expect(columnWidth(r, 'size')).toBe(COLUMN_DEFS.size.width + 24);
    expect(columnWidth(r, 'name')).toBe(COLUMN_DEFS.name.width);
  });

  it('auto-fits to the widest cell plus padding, within the limits', () => {
    expect(autoFitWidth('size', [40, 70, 55])).toBe(82);
    expect(autoFitWidth('size', [])).toBe(COLUMN_DEFS.size.min);
    expect(autoFitWidth('name', [5000])).toBe(COLUMN_DEFS.name.max);
  });

  it('knows the row’s minimum width (where the list starts to scroll sideways)', () => {
    const d = defaultColumns();
    expect(minRowWidth(d)).toBe(COLUMN_DEFS.name.width + COLUMN_DEFS.size.width + COLUMN_DEFS.mtime.width + 2 * 8 + 2 * 12);
  });
});

describe('sorting', () => {
  const e = (p: Partial<FilesEntry> & { name: string }): FilesEntry => ({ kind: 'file', size: 0, mtime: null, ...p, perm: p.perm ?? null });
  const rows = [e({ name: 'b.php', size: 5, perm: 0o644, owner: 'www' }), e({ name: 'a.txt', size: 9, perm: 0o600, owner: 'root' }), e({ name: 'logs', kind: 'dir' }), e({ name: 'c', size: 1, owner: 'deploy' })];

  it('flips on the same header, starts ascending on another (dates newest first)', () => {
    expect(nextColumnSort({ key: 'name', desc: false }, 'name')).toEqual({ key: 'name', desc: true });
    expect(nextColumnSort({ key: 'name', desc: false }, 'size')).toEqual({ key: 'size', desc: false });
    expect(nextColumnSort({ key: 'name', desc: false }, 'mtime')).toEqual({ key: 'mtime', desc: true });
  });

  it('sorts by Type, Permissions and Owner, folders always first', () => {
    expect(sortFiles(rows, { key: 'kind', desc: false }, false).map((x) => x.name)).toEqual(['logs', 'c', 'b.php', 'a.txt']);
    expect(sortFiles(rows, { key: 'perm', desc: false }, false).map((x) => x.name)).toEqual(['logs', 'c', 'a.txt', 'b.php']);
    expect(sortFiles(rows, { key: 'owner', desc: true }, false).map((x) => x.name)).toEqual(['logs', 'b.php', 'a.txt', 'c']);
  });
});

describe('kept per surface', () => {
  it('saves and loads Files and Servers separately', () => {
    saveColumns('files', moveColumn(toggleColumn(defaultColumns(), 'kind'), 'mtime', 'name'));
    expect(visibleColumns(loadColumns('files'))).toEqual(['mtime', 'name', 'size', 'kind']);
    expect(visibleColumns(loadColumns('servers'))).toEqual(['name', 'size', 'mtime']);
    saveColumns('servers', setColumnWidth(defaultColumns(), 'size', 120));
    expect(columnWidth(loadColumns('servers'), 'size')).toBe(120);
    expect(columnWidth(loadColumns('files'), 'size')).toBe(COLUMN_DEFS.size.width);
  });

  it('gives the narrow Servers panel narrower default widths, kept through a save and a reset', () => {
    const s = loadColumns('servers');
    expect(s.surface).toBe('servers');
    expect(minRowWidth(toggleColumn(s, 'perm'))).toBeLessThanOrEqual(440);
    saveColumns('servers', { ...s, sort: { key: 'size', desc: false } });
    const back = loadColumns('servers');
    expect(columnWidth(back, 'name')).toBe(columnWidth(s, 'name'));
    expect(columnWidth(resetColumns(setColumnWidth(back, 'name', 300)), 'name')).toBe(columnWidth(s, 'name'));
    expect(columnWidth(s, 'name')).toBeLessThan(columnWidth(defaultColumns(), 'name'));
  });

  it('carries the Servers panel’s old Permissions switch over', () => {
    mem.set('envkit.ssh.permCol', '1');
    expect(visibleColumns(loadColumns('servers'))).toContain('perm');
    expect(visibleColumns(loadColumns('files'))).not.toContain('perm');
  });

  it('repairs anything odd read back (unknown ids, duplicates, Name hidden, bad widths)', () => {
    const p = normalizeColumns({ order: ['size', 'bogus', 'size', 'name'], hidden: ['name', 'mtime', 'x'], widths: { size: 3, name: 'wide', zz: 4 }, sort: { key: 'nope' } });
    expect(p.order).toEqual(['size', 'name', 'mtime', 'kind', 'perm', 'owner']);
    expect(p.hidden).toEqual(['mtime']);
    expect(p.widths).toEqual({ size: COLUMN_DEFS.size.min });
    expect(p.sort).toEqual({ key: 'name', desc: false });
    mem.set('envkit.files.columns', '{not json');
    expect(loadColumns('files')).toEqual(defaultColumns());
  });
});
