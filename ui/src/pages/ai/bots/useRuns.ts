import { useEffect, useState } from 'react';
import type { RunRecord } from '@shared/ai-ops';
import { envkit } from '@/lib/envkit';

/** Every AI Ops run, newest first, kept live from the engine's run events. */
export function useRuns(): { runs: RunRecord[]; loaded: boolean } {
  const [runs, setRuns] = useState<RunRecord[]>([]);
  const [loaded, setLoaded] = useState(false);

  useEffect(() => {
    let cancelled = false;
    void envkit.aiops
      .runs()
      .then((list) => {
        if (!cancelled) setRuns(list);
      })
      .catch(() => undefined)
      .finally(() => !cancelled && setLoaded(true));
    const off = envkit.aiops.onRun((run) => {
      setRuns((prev) => {
        const i = prev.findIndex((r) => r.id === run.id);
        if (i === -1) return [run, ...prev];
        const next = prev.slice();
        next[i] = run;
        return next;
      });
    });
    const offRemoved = envkit.aiops.onRunsRemoved((ids) => {
      const gone = new Set(ids);
      setRuns((prev) => prev.filter((r) => !gone.has(r.id)));
    });
    return () => {
      cancelled = true;
      off();
      offRemoved();
    };
  }, []);

  return { runs, loaded };
}
