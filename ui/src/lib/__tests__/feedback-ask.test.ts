import { describe, expect, it } from 'vitest';
import { canSendFeedback, DAY_MS, laterAction, shouldAskFeedback, type FeedbackAskInput } from '../feedback-ask';

const now = 100 * DAY_MS;
const ready: FeedbackAskInput = {
  nowMs: now,
  firstSeenMs: now - 3 * DAY_MS,
  activeDays: 3,
  hadSuccess: true,
  given: false,
  prompted: false,
  snoozeUntilMs: 0,
  snoozeCount: 0,
  freshSession: false,
  canSend: true,
};

describe('shouldAskFeedback', () => {
  it('asks once every condition holds', () => {
    expect(shouldAskFeedback(ready)).toBe(true);
  });

  it('never in the first days', () => {
    expect(shouldAskFeedback({ ...ready, firstSeenMs: now - 3 * DAY_MS + 1 })).toBe(false);
    expect(shouldAskFeedback({ ...ready, firstSeenMs: 0 })).toBe(false);
  });

  it('never when feedback could not be sent (usage data off, a test build)', () => {
    expect(shouldAskFeedback({ ...ready, canSend: false })).toBe(false);
  });

  it('needs three different days of use', () => {
    expect(shouldAskFeedback({ ...ready, activeDays: 2 })).toBe(false);
    expect(shouldAskFeedback({ ...ready, activeDays: 9 })).toBe(true);
  });

  it('needs a real success', () => {
    expect(shouldAskFeedback({ ...ready, hadSuccess: false })).toBe(false);
  });

  it('never in the first session after an install or update', () => {
    expect(shouldAskFeedback({ ...ready, freshSession: true })).toBe(false);
  });

  it('never again after feedback or "Don\'t ask again" (existing users keep their state)', () => {
    expect(shouldAskFeedback({ ...ready, given: true })).toBe(false);
    expect(shouldAskFeedback({ ...ready, prompted: true })).toBe(false);
  });

  it('waits out a snooze and allows one snooze only', () => {
    expect(shouldAskFeedback({ ...ready, snoozeCount: 1, snoozeUntilMs: now + 1 })).toBe(false);
    expect(shouldAskFeedback({ ...ready, snoozeCount: 1, snoozeUntilMs: now })).toBe(true);
    expect(shouldAskFeedback({ ...ready, snoozeCount: 2, snoozeUntilMs: 0 })).toBe(false);
  });
});

describe('laterAction', () => {
  it('snoozes the first time, stops the second', () => {
    expect(laterAction(0)).toBe('snooze');
    expect(laterAction(1)).toBe('stop');
  });
});

describe('canSendFeedback', () => {
  it('only when usage data is on (an older engine without the field answers on send)', () => {
    expect(canSendFeedback('on')).toBe(true);
    expect(canSendFeedback(undefined)).toBe(true);
    expect(canSendFeedback('off')).toBe(false);
    expect(canSendFeedback('env')).toBe(false);
    expect(canSendFeedback('build')).toBe(false);
  });
});
