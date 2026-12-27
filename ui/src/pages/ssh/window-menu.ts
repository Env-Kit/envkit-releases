/**
 * Servers → SSH torn-off windows: what a tab's menu offers to move it, and
 * what closing a torn-off window does. Pure, unit-tested (__tests__/window-menu.test.ts).
 */
import type { SshTabView } from '@shared/ssh';
import { MAIN_WINDOW } from '@/lib/ssh-layout';

/** Torn-off windows at most (desktop ssh.rs MAX_WINDOWS). */
export const MAX_WINDOWS = 8;

export type MoveTarget = { to: 'new' } | { to: 'window'; label: string; n: number } | { to: 'main' };

/** `ssh-3` → 3 (the main window is 1). */
export function windowNumber(label: string): number {
  const m = /^ssh-(\d+)$/.exec(label);
  return m ? Number(m[1]) : 1;
}

/**
 * Where a strip tab of window `self` can go: a new window (not for the only tab of a torn-off
 * window: move the window instead), each other open window, and main from a torn-off one.
 */
export function moveTargets(self: string, live: readonly string[], groupsHere: number): MoveTarget[] {
  const out: MoveTarget[] = [];
  const inWindow = self !== MAIN_WINDOW;
  if (!(inWindow && groupsHere < 2)) out.push({ to: 'new' });
  for (const l of [...live].sort((a, b) => windowNumber(a) - windowNumber(b))) if (l !== self) out.push({ to: 'window', label: l, n: windowNumber(l) });
  if (inWindow) out.push({ to: 'main' });
  return out;
}

/** Closing a torn-off window: close at once when nothing is connected (its dead tabs go too), else ask. */
export function closePlan(views: Pick<SshTabView, 'tab' | 'state'>[]): { ask: boolean; connected: string[]; all: string[] } {
  const connected = views.filter((v) => v.state.phase === 'connected' || v.state.phase === 'connecting' || v.state.phase === 'authenticating' || v.state.phase === 'hostKey').map((v) => v.tab);
  return { ask: connected.length > 0, connected, all: views.map((v) => v.tab) };
}
