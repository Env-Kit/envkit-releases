/**
 * Another window's Files or Servers tab dragged over the main window while no page here shows a
 * tab strip for it (another page is open): a ring round the window says it is taken here (the tab
 * opens on its page). Pages with a strip show their own marker (lib/tab-drag.ts useTabDropTarget).
 * The ring keeps clear of the title bar (and the macOS traffic lights); the hint is on the drag ghost.
 */
import { useUnclaimedDrop } from '@/lib/tab-drag';

export function TabDropRing() {
  const over = useUnclaimedDrop();
  if (!over) return null;
  return <div className="tab-drop-ring" aria-hidden />;
}
