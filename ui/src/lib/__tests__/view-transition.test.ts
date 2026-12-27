import { describe, expect, it } from 'vitest';
import { takeNavigationTicket } from '../view-transition';

describe('takeNavigationTicket', () => {
  it('only the newest navigation stays current', () => {
    const logs = takeNavigationTicket();
    const cron = takeNavigationTicket();
    expect(cron()).toBe(true);
    // Logs' chunk arrives after the Cron click: it must not navigate.
    expect(logs()).toBe(false);
  });

  it('a click on the page already shown still cancels an earlier pending one', () => {
    const pending = takeNavigationTicket();
    takeNavigationTicket(); // clicked the current page: no navigation, but the newest
    expect(pending()).toBe(false);
  });
});
