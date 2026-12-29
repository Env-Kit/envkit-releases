import { errorMessage } from '@/lib/error-text';

/**
 * Reads a site for its page. Reads overlap (the page asks every two seconds while a dev server
 * starts) and can be answered out of order: an answer is dropped once a later read's is shown, or
 * an old "stopped" would replace "running" and stay. A slow engine still updates the page, because
 * an answer counts until a newer one is there, not only when it is the last one asked for.
 */
export function siteDetailLoader<D, N>(
  read: { detail: () => Promise<D>; node: () => Promise<N> },
  show: { detail: (d: D) => void; notFound: () => void; failed: (reason: string) => void; node: (n: N) => void },
): () => Promise<void> {
  let asked = 0;
  let askedNode = 0;
  let shownDetail = 0;
  let shownNode = 0;
  return async () => {
    const mine = ++asked;
    try {
      const d = await read.detail();
      if (mine > shownDetail) {
        shownDetail = mine;
        show.detail(d);
      }
    } catch (e) {
      // Only the engine's own "Site not found: <name>" means the site is gone. Anything else (the
      // engine restarting, a timeout) is a failed read: say why and offer Retry.
      const reason = errorMessage(e);
      if (mine > shownDetail) {
        if (/site not found/i.test(reason)) {
          shownDetail = mine;
          show.notFound();
        } else show.failed(reason);
      }
    }
    // In the order the Node reads begin: that of an older load can be the newer one, when its
    // detail took longer.
    const mineNode = ++askedNode;
    try {
      const n = await read.node();
      if (mineNode > shownNode) {
        shownNode = mineNode;
        show.node(n);
      }
    } catch {
      // ignore — Node info is best-effort
    }
  };
}
