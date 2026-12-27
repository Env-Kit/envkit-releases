import type { IconName } from '@/components/Icon';

/**
 * Shared view choices for the live debug streams (the Dumps page and Site → Debug),
 * so the two can't drift apart again (#161).
 */

/** Events arrive oldest → newest; both views show the newest first. */
export function newestFirst<T>(events: readonly T[]): T[] {
  return [...events].reverse();
}

/** The pause/resume toggle: a pause icon while live, play while paused. */
export function pauseControl(paused: boolean): { icon: IconName; action: 'pause' | 'resume' } {
  return paused ? { icon: 'play', action: 'resume' } : { icon: 'pause', action: 'pause' };
}
