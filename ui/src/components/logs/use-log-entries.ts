import { useCallback, useEffect, useRef, useState } from 'react';
import { envkit } from '@/lib/envkit';
import { prettifyError } from '@/lib/pretty-error';
import { appendChunk, type LiveState } from '@/lib/log-view';
import type { LogFormat } from '@shared/log-parse';

/** First window read; "Load older" grows it ×4 up to the engine's 16 MB. */
const FIRST_WINDOW = 2 * 1024 * 1024;
const MAX_WINDOW = 16 * 1024 * 1024;
/** How long a followed entry counts as "new" (its enter animation). */
const NEW_MS = 1200;

export interface EntriesMeta {
  file: string;
  size: number;
  mtime: number | null;
  start: number;
  end: number;
  format: LogFormat;
  parseMs: number;
  /** The window was read around a linked entry and doesn't reach the end of the file. */
  anchored: boolean;
}

/**
 * Entries of one log source, parsed in the main process, then followed live:
 * appends are parsed here with the same parser, starting exactly at the byte
 * the window ended (so nothing written in between is lost). Following stops
 * while the window is hidden or the user pauses, and catches up (re-reads)
 * when it resumes. Rotations/truncations re-read the window.
 */
export function useLogEntries(sourceId: string | null, opts: { anchor?: number | null } = {}) {
  const [live, setLive] = useState<LiveState | null>(null);
  const [meta, setMeta] = useState<EntriesMeta | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [paused, setPaused] = useState(false);
  const [following, setFollowing] = useState(false);
  const [fresh, setFresh] = useState<ReadonlySet<number>>(new Set());
  const [windowBytes, setWindowBytes] = useState(FIRST_WINDOW);
  const [anchor, setAnchor] = useState<number | null>(opts.anchor ?? null);
  // The anchor the current window was read for (a link waits for its own window).
  const [loadedAnchor, setLoadedAnchor] = useState<number | null | undefined>(undefined);
  const liveRef = useRef<LiveState | null>(null);
  const gen = useRef(0);

  useEffect(() => {
    setAnchor(opts.anchor ?? null);
  }, [opts.anchor, sourceId]);

  useEffect(() => {
    setWindowBytes(FIRST_WINDOW);
    setPaused(false);
  }, [sourceId]);

  const [reloadTick, setReloadTick] = useState(0);
  const reload = useCallback(() => setReloadTick((n) => n + 1), []);

  useEffect(() => {
    if (!sourceId) {
      setLive(null);
      setMeta(null);
      return;
    }
    const id = sourceId;
    const my = ++gen.current;
    let off: (() => void) | null = null;
    let followed = false;
    let timers: ReturnType<typeof setTimeout>[] = [];

    const stopFollow = () => {
      off?.();
      off = null;
      if (followed) void envkit.logs.unfollow(id).catch(() => {});
      followed = false;
      setFollowing(false);
    };

    const start = async () => {
      stopFollow();
      setLoading(true);
      setError(null);
      try {
        const w = await envkit.logs.entries(id, { maxBytes: windowBytes, ...(anchor !== null ? { anchor } : {}) });
        if (my !== gen.current) return;
        const state: LiveState = { format: w.format, entries: w.entries, dropped: 0, next: w.end, carry: '' };
        liveRef.current = state;
        setLive(state);
        const anchored = w.end < w.size;
        setLoadedAnchor(anchor);
        setMeta({ file: w.file, size: w.size, mtime: w.mtime, start: w.start, end: w.end, format: w.format, parseMs: w.parseMs, anchored });
        if (anchored || paused || document.hidden) return;
        off = envkit.logs.onAppend(({ id: sid, chunk, event, offset }) => {
          if (sid !== id || my !== gen.current) return;
          if (event) {
            if (event.kind === 'rotated' || event.kind === 'truncated' || event.kind === 'switched') reload();
            return;
          }
          const cur = liveRef.current;
          if (!cur || !chunk) return;
          const r = appendChunk(cur, chunk, offset);
          if (r.state === cur) return;
          liveRef.current = r.state;
          setLive(r.state);
          setMeta((m) => (m ? { ...m, end: r.state.next, size: Math.max(m.size, r.state.next) } : m));
          if (r.added > 0) {
            const added = r.state.entries.slice(-r.added).map((e) => e.offset);
            setFresh((prev) => new Set([...prev, ...added]));
            timers.push(
              setTimeout(() => {
                setFresh((prev) => {
                  const next = new Set(prev);
                  for (const o of added) next.delete(o);
                  return next;
                });
              }, NEW_MS),
            );
          }
        });
        followed = true;
        setFollowing(true);
        await envkit.logs.follow(id, w.end);
      } catch (err) {
        if (my === gen.current) setError(prettifyError(err));
      } finally {
        if (my === gen.current) setLoading(false);
      }
    };

    const onVisibility = () => {
      if (document.hidden) stopFollow();
      else void start();
    };
    void start();
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      gen.current++;
      document.removeEventListener('visibilitychange', onVisibility);
      stopFollow();
      for (const t of timers) clearTimeout(t);
      timers = [];
    };
  }, [sourceId, windowBytes, anchor, paused, reloadTick, reload]);

  const loadOlder = useCallback(() => setWindowBytes((b) => Math.min(MAX_WINDOW, b * 4)), []);
  const canLoadOlder = Boolean(meta && meta.start > 0 && windowBytes < MAX_WINDOW);
  const backToLatest = useCallback(() => setAnchor(null), []);

  return {
    entries: live?.entries ?? [],
    dropped: live?.dropped ?? 0,
    meta,
    loading,
    error,
    paused,
    setPaused,
    following,
    fresh,
    reload,
    loadOlder,
    canLoadOlder,
    /** Re-read the window around an older byte offset (a link, a whole-file search hit). */
    jumpTo: setAnchor,
    loadedAnchor,
    backToLatest,
  };
}
