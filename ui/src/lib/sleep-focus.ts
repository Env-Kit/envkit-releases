/**
 * Site Sleep focus hand-off. "Put to sleep" and "Wake" unmount the control the
 * user just pressed (the pill's panel / the Wake button), which drops keyboard
 * focus to <body>. The action records a one-shot request; the component that
 * mounts (or re-renders) for the new state consumes it and takes focus.
 *
 * Only the user's own action sets a request, so a state change from another
 * source (the store poll, the 1-hour re-sleep, MCP/CLI) never steals focus.
 *
 * - `'wake'`: after a sleep, focus the site's Wake button.
 * - `'awake'`: after a wake, focus the site's usage pill, else its title link
 *   / primary control.
 */
export type FocusTarget = 'wake' | 'awake';

/** Long enough for the store refresh that follows the action to re-render. */
const TTL_MS = 3000;

export interface FocusRequests {
  /** Record a request (replaces any earlier one for the site). */
  request(site: string, target: FocusTarget): void;
  /** Restart the clock of a still-pending request (after a slow engine call). */
  touch(site: string, target: FocusTarget): void;
  /** Drop the site's request (the action failed). */
  cancel(site: string): void;
  /** True once, for a fresh matching request; it is removed either way. */
  consume(site: string, target: FocusTarget): boolean;
}

export function createFocusRequests(now: () => number = Date.now): FocusRequests {
  const pending = new Map<string, { target: FocusTarget; at: number }>();
  return {
    request(site, target) {
      pending.set(site, { target, at: now() });
    },
    touch(site, target) {
      const p = pending.get(site);
      if (p && p.target === target) p.at = now();
    },
    cancel(site) {
      pending.delete(site);
    },
    consume(site, target) {
      const p = pending.get(site);
      if (!p || p.target !== target) return false;
      pending.delete(site);
      return now() - p.at <= TTL_MS;
    },
  };
}

/** The app-wide instance the Sites page, the site header and the pill share. */
export const sleepFocus = createFocusRequests();
