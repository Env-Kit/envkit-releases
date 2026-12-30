import { describe, expect, it, vi } from 'vitest';
import type { FilesSearchHit, FilesSearchResults } from '@shared/files';
import { startSearch, type FileSearchState, type SearchApi } from '../file-search';
import { filesCommandFor, filesShortcut } from '../files';
import { commandFor, shortcutLabel } from '../sftp';

const hit = (rel: string): FilesSearchHit => ({ name: rel.split('/').pop()!, path: `/www/${rel}`, rel, kind: 'file', targetDir: false });
const page = (p: Partial<FilesSearchResults>): FilesSearchResults => ({ hits: [], folders: 1, unreadable: 0, end: null, error: null, ...p });
const settle = () => new Promise((r) => setTimeout(r, 5));

function fake(pages: (FilesSearchResults | Error)[]) {
  const next = [...pages];
  const api = {
    search: vi.fn(async () => ({ id: 's1' })),
    searchResults: vi.fn(async () => {
      const r = next.shift();
      if (!r) return new Promise<FilesSearchResults>(() => {});
      if (r instanceof Error) throw r;
      return r;
    }),
    searchCancel: vi.fn(async () => ({ ok: true })),
  };
  const seen: FileSearchState[] = [];
  return { api: api as unknown as SearchApi & typeof api, seen, on: (s: FileSearchState) => void seen.push(s) };
}
const last = (seen: FileSearchState[]) => seen[seen.length - 1];

describe('startSearch', () => {
  it('collects the pages until the end', async () => {
    const f = fake([page({ hits: [hit('erp'), hit('a/erp.php')] }), page({}), page({ hits: [hit('b/erp')], folders: 9, unreadable: 2, end: 'results' })]);
    startSearch(f.api, { conn: 'ssh:1' }, '/www', 'erp', f.on);
    await settle();
    expect(f.api.search).toHaveBeenCalledWith({ conn: 'ssh:1' }, '/www', 'erp');
    expect(f.api.searchResults.mock.calls).toEqual([['s1', 0], ['s1', 2], ['s1', 2]]);
    expect(last(f.seen)).toMatchObject({ root: '/www', query: 'erp', folders: 9, unreadable: 2, end: 'results' });
    expect(last(f.seen).hits.map((h) => h.rel)).toEqual(['erp', 'a/erp.php', 'b/erp']);
  });

  it('ends the search in envkitd when it is stopped, also before its id is known', async () => {
    const f = fake([page({})]);
    const stop = startSearch(f.api, { tab: 't1' }, '/', 'x', f.on);
    await settle();
    stop();
    stop();
    expect(f.api.searchCancel.mock.calls).toEqual([['s1']]);

    const g = fake([]);
    startSearch(g.api, { tab: 't1' }, '/', 'x', g.on)();
    const told = g.seen.length;
    await settle();
    expect(g.api.searchCancel).toHaveBeenCalledWith('s1');
    expect(g.api.searchResults).not.toHaveBeenCalled();
    expect(g.seen.length).toBe(told);
  });

  it('asks nothing while the window is hidden, and says when the search ended meanwhile', async () => {
    const f = fake([Object.assign(new Error('That search has ended.'), { code: 'NOT_FOUND' })]);
    let show = () => {};
    startSearch(f.api, { conn: 'local' }, '/', 'x', f.on, () => new Promise((r) => (show = r)));
    await settle();
    expect(f.api.searchResults).not.toHaveBeenCalled();
    show();
    await settle();
    expect(last(f.seen).end).toBe('canceled');
    expect(f.api.searchCancel).not.toHaveBeenCalled();
  });

  it('ends the search in envkitd when its results can not be read', async () => {
    const f = fake([new Error('The connection to envkitd was lost.')]);
    startSearch(f.api, { conn: 'local' }, '/', 'x', f.on);
    await settle();
    expect(last(f.seen).end).toBe('failed');
    expect(f.api.searchCancel.mock.calls).toEqual([['s1']]);
  });

  it('reports a search that could not start', async () => {
    const f = fake([]);
    f.api.search.mockRejectedValue({ code: 'NOT_CONNECTED', message: "The server isn't open in Files." });
    startSearch(f.api, { conn: 'ssh:1' }, '/', 'x', f.on);
    await settle();
    expect(last(f.seen)).toMatchObject({ end: 'failed', error: "The server isn't open in Files." });
  });
});

it('has the same key in Files and Servers, next to the filter', () => {
  const key = (mac: boolean) => ({ key: 'F', shiftKey: true, ctrlKey: !mac, metaKey: mac });
  for (const mac of [false, true]) {
    expect(filesCommandFor(key(mac), mac)).toBe('search');
    expect(commandFor(key(mac), mac)).toBe('search');
  }
  expect([filesShortcut('search', false), shortcutLabel('search', false)]).toEqual(['Ctrl+Shift+F', 'Ctrl+Shift+F']);
});
