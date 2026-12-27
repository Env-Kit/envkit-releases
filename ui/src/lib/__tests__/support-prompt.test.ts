import { describe, expect, it } from 'vitest';
import { DISABLED_SUPPORT, type SupportConfig } from '../../../../shared/support';
import {
  ACTIVE_DAYS_KEY,
  RECURRING_MIN_ACTIVE_DAYS,
  dayKey,
  markRecurringSupportDone,
  readActiveDays,
  recordActiveDay,
  recurringSupportDone,
  shouldShowRecurringSupport,
} from '../support-prompt';

function memoryStorage(initial: Record<string, string> = {}) {
  const data = new Map(Object.entries(initial));
  return {
    getItem: (k: string) => data.get(k) ?? null,
    setItem: (k: string, v: string) => void data.set(k, v),
  };
}

const ON: SupportConfig = { enabled: true, url: 'https://ko-fi.com/envkit', goal: 350, raised: 40, currency: 'USD' };
const base = { config: ON, onboarded: true, activeDays: RECURRING_MIN_ACTIVE_DAYS, done: false, healthy: true };

describe('active days', () => {
  it('counts distinct local days, not launches', () => {
    const s = memoryStorage();
    const day = new Date(2026, 9, 1, 9);
    expect(recordActiveDay(s, day)).toBe(1);
    expect(recordActiveDay(s, new Date(2026, 9, 1, 23))).toBe(1);
    expect(recordActiveDay(s, new Date(2026, 9, 3, 8))).toBe(2);
    expect(readActiveDays(s)).toEqual(['2026-10-01', '2026-10-03']);
  });

  it('stops growing at the threshold', () => {
    const s = memoryStorage();
    for (let i = 0; i < 40; i++) recordActiveDay(s, new Date(2026, 9, 1 + i));
    expect(readActiveDays(s)).toHaveLength(RECURRING_MIN_ACTIVE_DAYS);
  });

  it('ignores corrupt storage', () => {
    expect(readActiveDays(memoryStorage({ [ACTIVE_DAYS_KEY]: '{' }))).toEqual([]);
    expect(readActiveDays(memoryStorage({ [ACTIVE_DAYS_KEY]: '["x", 4, "2026-10-01"]' }))).toEqual(['2026-10-01']);
  });

  it('formats the local calendar day', () => {
    expect(dayKey(new Date(2026, 0, 5, 23, 59))).toBe('2026-01-05');
  });
});

describe('shouldShowRecurringSupport', () => {
  it('shows on the 14th active day with the support card switched on', () => {
    expect(shouldShowRecurringSupport(base)).toBe(true);
    expect(shouldShowRecurringSupport({ ...base, activeDays: RECURRING_MIN_ACTIVE_DAYS - 1 })).toBe(false);
  });

  it('never shows again once dismissed or clicked', () => {
    const s = memoryStorage();
    expect(recurringSupportDone(s)).toBe(false);
    markRecurringSupportDone(s);
    expect(recurringSupportDone(s)).toBe(true);
    expect(shouldShowRecurringSupport({ ...base, done: true })).toBe(false);
  });

  it('stays hidden before onboarding, on a broken stack, or when support is switched off', () => {
    expect(shouldShowRecurringSupport({ ...base, onboarded: false })).toBe(false);
    expect(shouldShowRecurringSupport({ ...base, healthy: false })).toBe(false);
    expect(shouldShowRecurringSupport({ ...base, config: DISABLED_SUPPORT })).toBe(false);
  });
});
