/**
 * Default queue-worker label suggestion, shared by the renderer (pre-fill on the
 * Workers create form) and the engine (filling in an empty label when a new
 * worker is saved), so both agree on what a new, unnamed worker will be called.
 */

/**
 * Return the next free default label — "Worker 1", "Worker 2", … — skipping any
 * already present in `existing` (case-insensitive, matching the engine's
 * duplicate-label rule). Always returns a value (the search is unbounded but
 * `existing` is finite, so a free name is always found).
 */
export function nextQueueWorkerLabel(existing: string[]): string {
  const taken = new Set(
    existing.map((l) => l.trim().toLowerCase()).filter(Boolean),
  );
  for (let n = 1; ; n++) {
    const candidate = `Worker ${n}`;
    if (!taken.has(candidate.toLowerCase())) return candidate;
  }
}
