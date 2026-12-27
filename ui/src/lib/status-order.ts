import type { BundledService, Status } from '@/lib/types';

/**
 * Status answers don't come back in the order they were asked for: the 4 s poll that left just
 * before a restart (or a web server switch) could land after the refresh that follows it, and put
 * the old badge back until the next poll. Each request takes a number; an answer older than the
 * one already shown doesn't replace it.
 */
export class StatusOrder {
  private issued = 0;
  private live = 0;
  private full = 0;
  private holds = 0;
  /** Requests up to this one left before the last hold ended. */
  private stale = 0;

  /** Call right before asking. */
  issue(): number {
    this.issued += 1;
    return this.issued;
  }

  /**
   * While something runs whose in-between states are not to be shown: a web server switch that
   * fails has the new server selected until it goes back. Every answer asked for before the
   * returned function is called is dropped, also one that arrives later.
   */
  hold(): () => void {
    this.holds += 1;
    let held = true;
    return () => {
      if (!held) return;
      held = false;
      this.holds -= 1;
      this.stale = this.issued;
    };
  }

  private dropped(n: number): boolean {
    return this.holds > 0 || n <= this.stale;
  }

  /** The runtime-only poll: false when a later request was already applied. */
  acceptLive(n: number): boolean {
    if (this.dropped(n) || n < this.live) return false;
    this.live = n;
    return true;
  }

  /**
   * A full status. `keepLive`: a later poll was applied meanwhile, so its sites and catalogs are
   * wanted but its service states are not. `drop`: a later full status was.
   */
  acceptFull(n: number): 'all' | 'keepLive' | 'drop' {
    if (this.dropped(n) || n < this.full) return 'drop';
    this.full = n;
    if (n < this.live) return 'keepLive';
    this.live = n;
    return 'all';
  }
}

/** `next` with the service states `prev` shows (see `keepLive`). */
export function withLiveOf(prev: Status | null, next: Status): Status {
  if (!prev) return next;
  const shown = new Map(prev.bundledServices.map((b) => [b.id, b]));
  return {
    ...next,
    services: prev.services,
    bundledServices: next.bundledServices.map((b): BundledService => {
      const live = shown.get(b.id);
      return live ? { ...live, versions: b.versions } : b;
    }),
  };
}

/** The sites that were in `prev` and are gone from `next`. */
export function removedSites(prev: Status | null, next: Status | null): string[] {
  if (!prev?.sites || !next?.sites) return [];
  const left = new Set(next.sites.map((s) => s.name));
  return prev.sites.map((s) => s.name).filter((n) => !left.has(n));
}
