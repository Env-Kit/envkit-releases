/**
 * Files and Servers → search by name below a folder (envkit-core vfs/search.rs): starts a search,
 * collects its results as they come and ends it. While the window is hidden nothing is asked, and
 * envkitd ends a search nobody asks about.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { FilesAPI, FilesSearchEnd, FilesSearchHit, FilesSearchWhere } from '@shared/files';

export const SEARCH_FEATURE = 'feat-files-search';

export interface FileSearchState {
  /** The folder searched, and the name asked for. */
  root: string;
  query: string;
  hits: FilesSearchHit[];
  folders: number;
  unreadable: number;
  /** null: still searching. */
  end: FilesSearchEnd | null;
  error: string | null;
}

export type SearchApi = Pick<FilesAPI, 'search' | 'searchResults' | 'searchCancel'>;

const errOf = (e: unknown, k: 'message' | 'code') => (e && typeof e === 'object' && k in e ? String((e as Record<string, unknown>)[k] ?? '') : '');

/** Resolves once the window is visible. */
function whenVisible(): Promise<void> {
  if (typeof document === 'undefined' || !document.hidden) return Promise.resolve();
  return new Promise((done) => {
    const on = () => {
      if (document.hidden) return;
      document.removeEventListener('visibilitychange', on);
      done();
    };
    document.addEventListener('visibilitychange', on);
  });
}

/** Runs a search, telling `on` each step; the returned function ends it (nothing is told after). */
export function startSearch(api: SearchApi, where: FilesSearchWhere, root: string, query: string, on: (s: FileSearchState) => void, visible: () => Promise<void> = whenVisible): () => void {
  let stopped = false;
  let id: string | null = null;
  let s: FileSearchState = { root, query, hits: [], folders: 0, unreadable: 0, end: null, error: null };
  const tell = (p: Partial<FileSearchState>) => {
    s = { ...s, ...p };
    if (!stopped) on(s);
  };
  const cancel = (i: string) => void api.searchCancel(i).catch(() => undefined);
  tell({});
  void (async () => {
    try {
      const started = (await api.search(where, root, query)).id;
      if (stopped) return cancel(started);
      id = started;
      while (!stopped && !s.end) {
        await visible();
        if (stopped) return;
        const r = await api.searchResults(started, s.hits.length);
        tell({ hits: r.hits.length ? [...s.hits, ...r.hits] : s.hits, folders: r.folders, unreadable: r.unreadable, end: r.end, error: r.error });
      }
      if (!stopped) cancel(started);
    } catch (e) {
      // Not there any more: it ended while the window was hidden.
      if (id && errOf(e, 'code') === 'NOT_FOUND') tell({ end: 'canceled' });
      else {
        if (id) cancel(id);
        tell({ end: 'failed', error: errOf(e, 'message') || String(e) });
      }
    }
    id = null;
  })();
  return () => {
    if (stopped) return;
    stopped = true;
    if (id) cancel(id);
  };
}

export interface FileSearch {
  text: string;
  setText: (t: string) => void;
  state: FileSearchState | null;
  run: (root: string) => void;
  /** Ends a search under way; what it found stays. */
  stop: () => void;
}

/** One search of a pane or panel, ended when that goes away. Its last results stay for when it opens again. */
export function useFileSearch(api: SearchApi | undefined, where: FilesSearchWhere | null): FileSearch {
  const [text, setText] = useState('');
  const [state, setState] = useState<FileSearchState | null>(null);
  const end = useRef<(() => void) | null>(null);
  const key = where ? JSON.stringify(where) : '';
  const stop = useCallback(() => {
    end.current?.();
    end.current = null;
    setState((s) => (s && !s.end ? { ...s, end: 'canceled' } : s));
  }, []);
  // Another connection: its own results.
  useEffect(
    () => () => {
      end.current?.();
      end.current = null;
      setState(null);
    },
    [key],
  );
  const run = useCallback(
    (root: string) => {
      const q = text.trim();
      if (!api || !key || !q) return;
      end.current?.();
      end.current = startSearch(api, JSON.parse(key) as FilesSearchWhere, root, q, setState);
    },
    [api, key, text],
  );
  return useMemo(() => ({ text, setText, state, run, stop }), [text, state, run, stop]);
}
