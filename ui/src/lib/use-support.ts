import { useEffect, useState } from 'react';
import { DISABLED_SUPPORT, type SupportConfig } from '@shared/support';
import { envkit } from '@/lib/envkit';

/**
 * The support card's remote config, read from main (which owns the fetch and
 * its refresh). Asked on mount and when the window becomes visible (each ask
 * lets main re-fetch a total older than 5 min), and
 * pushed by main whenever a fetch changes it — no renderer interval.
 */
export function useSupportConfig(): SupportConfig {
  const [config, setConfig] = useState<SupportConfig>(DISABLED_SUPPORT);
  useEffect(() => {
    let alive = true;
    const load = () => {
      envkit.support
        .get()
        .then((c) => {
          if (alive) setConfig(c);
        })
        .catch(() => {});
    };
    load();
    const onVisibility = () => {
      if (!document.hidden) load();
    };
    document.addEventListener('visibilitychange', onVisibility);
    // Main pushes the config when its fetch changes it (first launch: off → on).
    const unsubscribe = envkit.support.onChanged((c) => {
      if (alive) setConfig(c);
    });
    return () => {
      alive = false;
      document.removeEventListener('visibilitychange', onVisibility);
      unsubscribe();
    };
  }, []);
  return config;
}
