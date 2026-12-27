/**
 * Windows glass window: main turns `backgroundThrottling` off for it, so Chromium
 * keeps the last frame while minimized and a restore shows the UI at once instead
 * of an empty acrylic pane until the software compositor repaints.
 * With throttling off, Chromium no longer flips `document.hidden` on
 * minimize/hide, so every poll and animation that gates on it would keep running.
 * Main sends the real state instead, and this makes `document.hidden` /
 * `visibilityState` follow it and fires `visibilitychange`, so those gates keep
 * working unchanged (idle CPU stays near zero while minimized or in the tray).
 */
type Subscribe = ((callback: (hidden: boolean) => void) => () => void) | undefined;

export function installWindowHiddenBridge(subscribe: Subscribe, doc: Document = document): () => void {
  if (!subscribe) return () => undefined;
  let forced: boolean | null = null;
  const apply = (hidden: boolean) => {
    if (forced === hidden) return;
    const wasHidden = doc.hidden;
    if (hidden) {
      Object.defineProperty(doc, 'hidden', { configurable: true, get: () => true });
      Object.defineProperty(doc, 'visibilityState', { configurable: true, get: () => 'hidden' });
    } else {
      // Drop the overrides: the prototype's real getters take over again.
      delete (doc as unknown as Record<string, unknown>).hidden;
      delete (doc as unknown as Record<string, unknown>).visibilityState;
    }
    forced = hidden;
    if (doc.hidden !== wasHidden) doc.dispatchEvent(new Event('visibilitychange'));
  };
  return subscribe(apply);
}
