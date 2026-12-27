import { useCallback, useEffect, useRef, useState } from 'react';
import type { ShareCheck } from '@shared/ipc';
import { envkit } from '@/lib/envkit';

/** Longer than the engine's own limit (2 s): an engine that doesn't answer never holds up a start. */
const WAIT_MS = 5000;

export interface ShareCheckState {
  /** The engine can say it (not the classic app). */
  supported: boolean;
  /** The last answer; kept while a new one is on its way, so nothing jumps. */
  check: ShareCheck | null;
  /** The last look failed or took too long, so `check` is null or old. */
  failed: boolean;
  /** Look again; the new answer, or null when there is none. */
  recheck: () => Promise<ShareCheck | null>;
  /** The answer to act on: the one that is there, else the one on its way. */
  settled: () => Promise<ShareCheck | null>;
}

/** What a share of the site hides (share.check), asked when `active` turns on, and again when `stamp` changes. Never polled. */
export function useShareCheck(name: string, active: boolean, stamp = ''): ShareCheckState {
  const supported = typeof envkit.share.check === 'function';
  const [state, setState] = useState<{ check: ShareCheck | null; failed: boolean }>({ check: null, failed: false });
  const seq = useRef(0);
  const pending = useRef<Promise<ShareCheck | null> | null>(null);

  const recheck = useCallback((): Promise<ShareCheck | null> => {
    const ask = envkit.share.check;
    if (!ask) return Promise.resolve(null);
    const mine = ++seq.current;
    const take = (check: ShareCheck | null) => {
      if (seq.current !== mine) return;
      pending.current = null;
      setState((last) => (check ? { check, failed: false } : { check: last.check, failed: true }));
    };
    let timer: ReturnType<typeof setTimeout> | undefined;
    const late = new Promise<null>((done) => {
      timer = setTimeout(() => done(null), WAIT_MS);
    });
    const answer = ask(name).catch(() => null);
    const look = Promise.race([answer, late]).then((check) => {
      clearTimeout(timer);
      take(check);
      return check;
    });
    // An answer after the limit still counts, unless a newer look is on its way.
    void answer.then((check) => check && take(check));
    pending.current = look;
    return look;
  }, [name]);

  useEffect(() => {
    if (active) void recheck();
  }, [active, recheck, stamp]);

  const current = useRef(state);
  current.current = state;
  const settled = useCallback(async () => (pending.current ? await pending.current : null) ?? current.current.check, []);

  return { supported, ...state, recheck, settled };
}
