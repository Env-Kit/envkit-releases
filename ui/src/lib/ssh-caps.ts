/**
 * Whether the SSH page may read `envkit.ssh.caps()`: the bridge asks envkitd for its op list at
 * startup, and a window opened later (a torn-off Servers window, a reload) rendered before it
 * came in read every feature as "off" (no stats row, no Snippets, fewer file actions). The page
 * waits for the list, at most a few seconds; a build without capsKnown has nothing to wait for.
 */
import { useEffect, useState, useSyncExternalStore } from 'react';
import { envkit } from '@/lib/envkit';

const noop = () => {};

export function useSshCapsReady(): boolean {
  const api = envkit.ssh;
  const known = useSyncExternalStore(
    (cb) => api?.onCaps?.(cb) ?? noop,
    () => !api?.capsKnown || api.capsKnown(),
    () => true,
  );
  const [waited, setWaited] = useState(false);
  useEffect(() => {
    if (known || !api?.capsReady) return;
    let live = true;
    void api
      .capsReady()
      .catch(() => {})
      .then(() => {
        if (live) setWaited(true);
      });
    return () => {
      live = false;
    };
  }, [known, api]);
  return known || waited;
}
