import type { PollItem } from '@shared/ipc';

/**
 * "New since you last looked" for the polls panel: the ids and vote counts the
 * user has seen, kept in localStorage. A poll whose id isn't in the snapshot is
 * new; one whose up/down moved is changed. The user's own vote never counts as
 * a change (the panel records it as seen right after voting).
 */
export type PollsSnapshot = Record<string, { up: number; down: number }>;

export const POLLS_SEEN_KEY = 'envkit.polls.seen';
export const POLLS_COLLAPSED_KEY = 'envkit.polls.collapsed';

export interface PollsDiff {
  newIds: string[];
  changedIds: string[];
}

export function diffPolls(seen: PollsSnapshot, polls: readonly PollItem[]): PollsDiff {
  const newIds: string[] = [];
  const changedIds: string[] = [];
  for (const p of polls) {
    const prev = seen[p.id];
    if (!prev) newIds.push(p.id);
    else if (prev.up !== p.up || prev.down !== p.down) changedIds.push(p.id);
  }
  return { newIds, changedIds };
}

export function hasPollChanges(diff: PollsDiff): boolean {
  return diff.newIds.length > 0 || diff.changedIds.length > 0;
}

/** The snapshot for exactly these polls (removed ones drop out, so it can't grow forever). */
export function snapshotOf(polls: readonly PollItem[]): PollsSnapshot {
  const out: PollsSnapshot = {};
  for (const p of polls) out[p.id] = { up: p.up, down: p.down };
  return out;
}

/** Marks one poll's current counts as seen, keeping the rest. */
export function withPollSeen(seen: PollsSnapshot, poll: PollItem): PollsSnapshot {
  return { ...seen, [poll.id]: { up: poll.up, down: poll.down } };
}

function isSnapshot(v: unknown): v is PollsSnapshot {
  if (!v || typeof v !== 'object' || Array.isArray(v)) return false;
  return Object.values(v as Record<string, unknown>).every(
    (e) =>
      !!e &&
      typeof e === 'object' &&
      typeof (e as { up?: unknown }).up === 'number' &&
      typeof (e as { down?: unknown }).down === 'number',
  );
}

export function readPollsSeen(storage: Pick<Storage, 'getItem'> | undefined = safeStorage()): PollsSnapshot {
  try {
    const raw = storage?.getItem(POLLS_SEEN_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    return isSnapshot(parsed) ? parsed : {};
  } catch {
    return {};
  }
}

export function writePollsSeen(
  seen: PollsSnapshot,
  storage: Pick<Storage, 'setItem'> | undefined = safeStorage(),
): void {
  try {
    storage?.setItem(POLLS_SEEN_KEY, JSON.stringify(seen));
  } catch {
    /* best-effort: worst case the next launch shows the items as new again */
  }
}

/**
 * Collapsed state: the user's own choice wins; with none stored the panel opens,
 * except on a narrow window where it would squeeze the page.
 */
export function readPollsCollapsed(
  storage: Pick<Storage, 'getItem'> | undefined = safeStorage(),
  windowWidth = typeof window === 'undefined' ? 1200 : window.innerWidth,
): boolean {
  try {
    const raw = storage?.getItem(POLLS_COLLAPSED_KEY);
    if (raw === '1') return true;
    if (raw === '0') return false;
  } catch {
    /* fall through to the default */
  }
  return windowWidth < NARROW_WINDOW_PX;
}

export const NARROW_WINDOW_PX = 1000;

export function writePollsCollapsed(
  collapsed: boolean,
  storage: Pick<Storage, 'setItem'> | undefined = safeStorage(),
): void {
  try {
    storage?.setItem(POLLS_COLLAPSED_KEY, collapsed ? '1' : '0');
  } catch {
    /* best-effort */
  }
}

function safeStorage(): Storage | undefined {
  try {
    return typeof window === 'undefined' ? undefined : window.localStorage;
  } catch {
    return undefined;
  }
}

/**
 * The optimistic result of a vote: `value` is the button pressed; pressing the
 * user's current vote again clears it (0). Counts never go below zero.
 */
export function applyVote(poll: PollItem, pressed: 1 | -1): PollItem {
  const next: -1 | 0 | 1 = poll.myVote === pressed ? 0 : pressed;
  let { up, down } = poll;
  if (poll.myVote === 1) up -= 1;
  if (poll.myVote === -1) down -= 1;
  if (next === 1) up += 1;
  if (next === -1) down += 1;
  return { ...poll, myVote: next, up: Math.max(0, up), down: Math.max(0, down) };
}
