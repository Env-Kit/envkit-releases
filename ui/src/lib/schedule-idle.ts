/** Run work after first paint so navigation stays snappy (AI client probes are slow). */
export function scheduleWhenIdle(fn: () => void, timeoutMs = 2500): () => void {
  if (typeof requestIdleCallback === 'function') {
    const id = requestIdleCallback(fn, { timeout: timeoutMs });
    return () => cancelIdleCallback(id);
  }
  const id = window.setTimeout(fn, 50);
  return () => window.clearTimeout(id);
}
