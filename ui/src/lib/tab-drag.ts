/**
 * Tab drags between windows, the page's side (the shell's: desktop/src/tab_drag.rs).
 *
 * - `ghostDrag`: while a dragged Files or Servers tab is out of its window, the shell's ghost
 *   window follows the pointer over the desktop and other windows (Chrome-style). Started the first
 *   time the tab leaves the window, so a drag along the strip costs nothing. Until it is up (or
 *   where there is none: Wayland, the classic app) the page draws its own ghost; never both.
 * - `useTabDropTarget`: another window's tab dragged over this one (page pixels), for the strip's
 *   drop marker. A window whose page shows no strip for that kind gets a ring (TabDropRing in App).
 *
 * The ghost's life is a small state machine (`ghostDrag`), unit-tested in __tests__/tab-drag.test.ts.
 */
import { useEffect, useState } from 'react';
import type { TabDragAPI, TabDragKind, TabDragOver, TabDragStart } from '@shared/tab-drag';

/** The shell's tab-drag calls; undefined without one (the classic app, tests). Read late, not at import. */
export function tabDragApi(): TabDragAPI | undefined {
  return typeof window === 'undefined' ? undefined : (window.envkit?.tabDrag ?? undefined);
}

export type GhostApi = Pick<TabDragAPI, 'start' | 'out' | 'end'>;

export interface GhostDrag {
  /** The tab is out of its window (or back in). */
  setOut: (out: boolean) => void;
  /** The shell's ghost is up. */
  readonly live: boolean;
  /** No shell ghost (none here, or it failed): the page draws its own while the tab is out. */
  readonly pageGhost: boolean;
  /** Let go or cancelled. */
  end: () => void;
}

/**
 * One drag's ghost. `api` absent: the page's own ghost only. `onLive` hears when the shell's ghost
 * comes up or turns out to be unavailable (to re-render the page's).
 */
export function ghostDrag(api: GhostApi | null | undefined, start: () => TabDragStart, onLive?: (live: boolean) => void): GhostDrag {
  let phase: 'idle' | 'starting' | 'live' | 'none' | 'ended' = api ? 'idle' : 'none';
  let id: number | null = null;
  let want = false;
  let sent = true;
  const sync = () => {
    if (phase !== 'live' || id === null || want === sent) return;
    sent = want;
    void api!.out(id, want).catch(() => undefined);
  };
  return {
    setOut(out) {
      want = out;
      if (phase === 'idle' && out) {
        phase = 'starting';
        api!.start(start()).then(
          (got) => {
            // Ended while the window was being built: the shell closes it.
            if (phase === 'ended') {
              if (got !== null) void api!.end(got).catch(() => undefined);
              return;
            }
            if (got === null) {
              phase = 'none';
              onLive?.(false);
              return;
            }
            id = got;
            phase = 'live';
            sent = true;
            onLive?.(true);
            sync();
          },
          () => {
            if (phase === 'ended') return;
            phase = 'none';
            onLive?.(false);
          },
        );
        return;
      }
      sync();
    },
    get live() {
      return phase === 'live';
    },
    get pageGhost() {
      return phase === 'none';
    },
    end() {
      if (phase === 'ended') return;
      const was = phase;
      phase = 'ended';
      if (was === 'live' && id !== null) void api!.end(id).catch(() => undefined);
    },
  };
}

/** The ghost's start for a tab of `kind` called `name` (theme and direction from the page). */
export function ghostStart(kind: TabDragKind, name: string, hintNew: string, hintMove: string): TabDragStart {
  const root = document.documentElement;
  return { kind, name, hintNew, hintMove, theme: root.classList.contains('dark') ? 'dark' : 'light', rtl: root.dir === 'rtl' };
}

// Pages that show their own marker for a kind (their tab strip): the ring stays off for it.
const claims: Record<TabDragKind, number> = { files: 0, ssh: 0 };

/** `over` for `kind` only (another kind's tab doesn't drop here). */
export function overFor(kind: TabDragKind, over: TabDragOver | null): TabDragOver | null {
  return over && over.kind === kind ? over : null;
}

function useOver(filter: (o: TabDragOver) => boolean): TabDragOver | null {
  const [over, setOver] = useState<TabDragOver | null>(null);
  useEffect(() => {
    const api = tabDragApi();
    if (!api?.onOver) return;
    // The shell always says when the pointer leaves or the drag ends (or gives up after 2 min).
    return api.onOver((o) => setOver(o && filter(o) ? o : null));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return over;
}

/** Another window's `kind` tab dragged over this window: where the pointer is (page pixels), else null. */
export function useTabDropTarget(kind: TabDragKind): TabDragOver | null {
  useEffect(() => {
    claims[kind] += 1;
    return () => {
      claims[kind] -= 1;
    };
  }, [kind]);
  return useOver((o) => o.kind === kind);
}

/** A tab dragged over this window for which no page here shows a strip (the window-wide ring). */
export function useUnclaimedDrop(): TabDragOver | null {
  return useOver((o) => claims[o.kind] === 0);
}
