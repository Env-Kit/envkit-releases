// The search's view with fixed data; no i18n bundle, so text reads as its keys.
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import type { FileSearchState } from '@/lib/file-search';
import { FileSearch } from '../FileSearch';

const noop = () => {};
const state = (p: Partial<FileSearchState>): FileSearchState => ({ root: '/www', query: 'erp', hits: [], folders: 3, unreadable: 0, end: 'complete', error: null, ...p });
const html = (s: FileSearchState | null) => renderToStaticMarkup(createElement(FileSearch, { search: { text: 'erp', setText: noop, state: s, run: noop, stop: noop }, here: '/www', onGo: noop, onClose: noop }));

describe('FileSearch', () => {
  it('names each result with the folder it is in', () => {
    const h = html(state({ hits: [{ name: 'erp', path: '/www/erp', rel: 'erp', kind: 'dir', targetDir: true }, { name: 'erp.php', path: '/www/a/b/erp.php', rel: 'a/b/erp.php', kind: 'file', targetDir: false }, { name: 'erp.txt', path: 'C:\\w\\x\\erp.txt', rel: 'x\\erp.txt', kind: 'file', targetDir: false }] }));
    expect([...h.matchAll(/class="fs-in" dir="ltr">([^<]*)</g)].map((m) => m[1])).toEqual(['', 'a/b', 'x']);
    expect(h).toContain('files.search.found');
    expect(h).not.toContain('files.search.limit');
  });

  it('says when the list is incomplete and what could not be read', () => {
    for (const [end, key] of [['results', 'limitResults'], ['folders', 'limitFolders'], ['time', 'limitTime'], ['canceled', 'stopped'], ['failed', 'failed']] as const) {
      const h = html(state({ end, unreadable: 2 }));
      expect(h).toContain(`files.search.${key}`);
      expect(h).toContain('files.search.unreadable');
      // Nothing found so far is not "nothing there".
      expect(h).not.toContain('files.search.none');
    }
    expect(html(state({}))).toContain('files.search.none');
  });

  it('can be stopped while it runs', () => {
    expect(html(state({ end: null }))).toContain('files.search.stop');
    expect(html(null)).toContain('files.search.hint');
  });
});
