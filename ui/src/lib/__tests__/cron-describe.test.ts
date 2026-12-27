import { describe, expect, it } from 'vitest';
import { describeCron, relativeTime, upcomingRuns } from '../cron-describe';

describe('describeCron', () => {
  it('names the common shapes', () => {
    expect(describeCron('* * * * *')).toEqual({ key: 'everyMinute' });
    expect(describeCron('*/5 * * * *')).toEqual({ key: 'everyNMinutes', params: { n: 5 } });
    expect(describeCron('0 * * * *')).toEqual({ key: 'hourly' });
    expect(describeCron('15 * * * *')).toEqual({ key: 'hourlyAt', params: { m: '15' } });
    expect(describeCron('0 */6 * * *')).toEqual({ key: 'everyNHours', params: { n: 6 } });
    expect(describeCron('30 2 * * *')?.key).toBe('dailyAt');
    expect(describeCron('0 9 * * 1')).toMatchObject({ key: 'weeklyAt', params: { day: 'Monday' } });
    expect(describeCron('0 0 1 * *')).toMatchObject({ key: 'monthlyAt', params: { day: 1 } });
  });

  it('leaves anything fancier to the expression', () => {
    expect(describeCron('0 9 * * 1-5')).toBeNull();
    expect(describeCron('0 0 1 1 *')).toBeNull();
    expect(describeCron('nope')).toBeNull();
  });
});

describe('upcomingRuns', () => {
  it('lists the next runs, and nothing for an invalid expression', () => {
    const from = new Date(2026, 9, 14, 10, 7, 30);
    expect(upcomingRuns('*/5 * * * *', 3, from).map((d) => d.getMinutes())).toEqual([10, 15, 20]);
    expect(upcomingRuns('bad', 3, from)).toEqual([]);
  });
});

describe('relativeTime', () => {
  it('reads past and future in the UI language', () => {
    const now = new Date(2026, 9, 14, 10, 0, 0).getTime();
    expect(relativeTime(new Date(now + 42_000), 'en', now)).toBe('in 42 sec.');
    expect(relativeTime(new Date(now - 3 * 60_000), 'en', now)).toBe('3 min. ago');
    expect(relativeTime(null)).toBe('');
  });
});
