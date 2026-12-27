/**
 * Servers → sessions: drag rows to reorder them or move them to another group (pointer events,
 * not HTML5 drag-and-drop: the window's file-drop handling takes those). Press a row (anywhere but
 * its buttons) and move 5 px: the row dims, a label follows the pointer, and a line shows where it
 * lands (or the group under the pointer lights up: a list header or one in the Groups rail).
 * Escape cancels. The list scrolls while the pointer sits near its top or bottom edge.
 */
import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from 'react';
import type { SshSession } from '@shared/ssh';
import { dropPlan, type DropTarget, type MovePlan, type SessionGroup } from '@/lib/ssh';

export interface SessionDrag {
  ids: string[];
  name: string;
  x: number;
  y: number;
  target: DropTarget | null;
}

/** What the point is over: a session row's upper or lower half, or a group drop target. */
export function targetAt(x: number, y: number, dragged: string[]): DropTarget | null {
  const el = document.elementFromPoint(x, y) as HTMLElement | null;
  if (!el) return null;
  const row = el.closest<HTMLElement>('[data-session]');
  if (row?.dataset.session) {
    if (dragged.includes(row.dataset.session)) return null;
    const r = row.getBoundingClientRect();
    return { kind: 'row', id: row.dataset.session, after: y > r.top + r.height / 2 };
  }
  const g = el.closest<HTMLElement>('[data-drop-group]');
  if (g && g.dataset.dropGroup !== undefined) return { kind: 'group', group: g.dataset.dropGroup === '' ? null : g.dataset.dropGroup };
  return null;
}

const EDGE = 48;
const THRESHOLD = 5;

export function useSessionDrag({ enabled, groups, onMove }: { enabled: boolean; groups: SessionGroup[]; onMove: (ids: string[], plan: MovePlan) => void }) {
  const [drag, setDrag] = useState<SessionDrag | null>(null);
  // The handlers outlive a render: they read the newest groups and callback from here.
  const live = useRef({ groups, onMove });
  live.current = { groups, onMove };
  const stop = useRef<(() => void) | null>(null);
  useEffect(() => () => stop.current?.(), []);

  const onPointerDown = (e: ReactPointerEvent<HTMLElement>, s: SshSession) => {
    if (!enabled || e.button !== 0 || stop.current) return;
    // Its buttons and menu keep their own clicks.
    if ((e.target as HTMLElement).closest('button, a, input, select, textarea, [role="menu"]')) return;
    const scroller = (e.currentTarget as HTMLElement).closest<HTMLElement>('.ssh-main');
    const start = { x: e.clientX, y: e.clientY };
    let pointer = { ...start };
    let active = false;
    let target: DropTarget | null = null;
    const ids = [s.id];
    const update = () => {
      target = targetAt(pointer.x, pointer.y, ids);
      setDrag({ ids, name: s.name, x: pointer.x, y: pointer.y, target });
    };
    const onMovePointer = (ev: PointerEvent) => {
      pointer = { x: ev.clientX, y: ev.clientY };
      if (!active) {
        if (Math.hypot(pointer.x - start.x, pointer.y - start.y) < THRESHOLD) return;
        active = true;
        window.getSelection()?.removeAllRanges();
        document.body.classList.add('ssh-dragging');
      }
      update();
    };
    const tick = window.setInterval(() => {
      if (!active || !scroller) return;
      const r = scroller.getBoundingClientRect();
      const step = pointer.y < r.top + EDGE ? -12 : pointer.y > r.bottom - EDGE ? 12 : 0;
      if (step === 0) return;
      const before = scroller.scrollTop;
      scroller.scrollTop += step;
      if (scroller.scrollTop !== before) update();
    }, 16);
    const finish = (commit: boolean) => {
      window.clearInterval(tick);
      window.removeEventListener('pointermove', onMovePointer);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onCancel);
      window.removeEventListener('keydown', onKey, true);
      document.body.classList.remove('ssh-dragging');
      stop.current = null;
      setDrag(null);
      if (!commit || !active || !target) return;
      const plan = dropPlan(live.current.groups, ids, target);
      if (plan) live.current.onMove(ids, plan);
    };
    const onUp = () => finish(true);
    const onCancel = () => finish(false);
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key !== 'Escape' || !active) return;
      ev.preventDefault();
      ev.stopPropagation();
      finish(false);
    };
    stop.current = () => finish(false);
    window.addEventListener('pointermove', onMovePointer);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onCancel);
    window.addEventListener('keydown', onKey, true);
  };

  return { drag, onPointerDown };
}
