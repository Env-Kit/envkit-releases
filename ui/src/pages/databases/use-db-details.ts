import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  clearDbEngineDetailsCached,
  dbTargetKey,
  getDbEngineDetailsCached,
  loadDbEngineDetailsSequential,
  reloadDbEngineDetails,
  runningDbTargets,
  setDbEngineDetailsCached,
  snapshotDbEngineDetailsCache,
  type DbTarget,
} from '@/lib/databases-cache';
import type { DbEngineDetails } from '@shared/ipc';
import type { Status } from '@/lib/types';

/**
 * Live database/user lists for every running server. Loads when the page opens and on each
 * change of the running set (no polling) — the same progressive, sequential load the page
 * always had, shared by the Overview and the engine pages. A cached list shows at once and is
 * replaced by a fresh one: a site create/remove/import elsewhere in the app changes the
 * databases without this page knowing (a new site's database was missing until Reload).
 */
export function useDbDetails(status: Status | null) {
  // Every running server: each engine's main one plus extra MySQL/MariaDB
  // versions (#105). Joined into a string so the effect only reruns on a change.
  const runnableKey = useMemo(() => runningDbTargets(status).map(dbTargetKey).join(','), [status]);
  const [details, setDetails] = useState<Record<string, DbEngineDetails>>(
    snapshotDbEngineDetailsCache,
  );
  const [loading, setLoading] = useState<ReadonlySet<string>>(new Set());

  useEffect(() => {
    const targets = runningDbTargets(status);
    const activeKeys = new Set(targets.map(dbTargetKey));
    // Forget lists of servers that stopped, so a restart doesn't flash stale data.
    for (const key of Object.keys(snapshotDbEngineDetailsCache())) {
      if (!activeKeys.has(key)) clearDbEngineDetailsCached(key);
    }
    setDetails((prev) => {
      const stale = Object.keys(prev).filter((key) => !activeKeys.has(key));
      if (stale.length === 0) return prev;
      const next = { ...prev };
      for (const key of stale) delete next[key];
      return next;
    });

    if (targets.length === 0) return;

    let cancelled = false;
    const run = async () => {
      const pending = targets.filter((target) => !getDbEngineDetailsCached(target));
      if (pending.length > 0) {
        setLoading((prev) => {
          const next = new Set(prev);
          for (const target of pending) next.add(dbTargetKey(target));
          return next;
        });
      }
      await loadDbEngineDetailsSequential(targets, {
        fresh: true,
        onEngine: (d) => {
          if (cancelled) return;
          setDetails((prev) => ({ ...prev, [dbTargetKey(d)]: d }));
          setLoading((prev) => {
            const next = new Set(prev);
            next.delete(dbTargetKey(d));
            return next;
          });
        },
      });
    };

    void run();
    return () => {
      cancelled = true;
    };
    // runnableKey captures every change of `targets` that matters.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [runnableKey]);

  const onDetails = useCallback((d: DbEngineDetails) => {
    setDbEngineDetailsCached(d);
    setDetails((prev) => ({ ...prev, [dbTargetKey(d)]: d }));
  }, []);

  const reloadEngine = useCallback(async (target: DbTarget) => {
    const key = dbTargetKey(target);
    setLoading((prev) => new Set(prev).add(key));
    try {
      const data = await reloadDbEngineDetails(target);
      setDetails((prev) => ({ ...prev, [key]: data }));
    } finally {
      setLoading((prev) => {
        const next = new Set(prev);
        next.delete(key);
        return next;
      });
    }
  }, []);

  return { details, loading, onDetails, reloadEngine };
}
