import { useCallback } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';
import { loadRoute } from './prefetch-routes';

/**
 * The newest navigation wins. Each call takes a ticket; when the chunk it waited
 * for arrives, it navigates only if no later call was made meanwhile. Without it,
 * fast clicks (Logs, then Cron 150 ms later) landed out of order: Cron's chunk was
 * already cached and navigated at once, then Logs' first-visit chunk arrived and
 * pulled the window back to Logs.
 */
let latest = 0;

export function takeNavigationTicket(): () => boolean {
  const mine = ++latest;
  return () => mine === latest;
}

/**
 * Navigate once the target page's chunk is loaded, so its enter animation
 * (`.page-in` / `.pane-in`) plays on the real page instead of a Suspense
 * spinner. Deliberately NOT document.startViewTransition: that freezes the
 * whole window into snapshots — the old and new pages ghost over each other
 * and a named highlight is painted above the sidebar labels it slides under.
 * Live CSS keeps the gliding highlights live too.
 */
export function useTransitionNavigate() {
  const navigate = useNavigate();
  const { pathname } = useLocation();
  return useCallback(
    async (to: string) => {
      const current = takeNavigationTicket();
      if (to === pathname) return;
      await loadRoute(to).catch(() => undefined);
      if (current()) navigate(to);
    },
    [navigate, pathname],
  );
}
