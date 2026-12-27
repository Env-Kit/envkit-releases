import { describe, expect, it } from 'vitest';
import { nextStackHold, ttlFor, type StackHold, type StackHoldEvent, timeLeftAfterStop } from '../toast';

const run = (events: StackHoldEvent[], from: StackHold = { hovered: false, focused: false }) =>
  events.reduce(nextStackHold, from);

describe('toast stack hold', () => {
  it('holds while the pointer is over the stack or focus is inside it', () => {
    expect(run(['enter'])).toEqual({ hovered: true, focused: false });
    expect(run(['focus'])).toEqual({ hovered: false, focused: true });
    expect(run(['enter', 'leave'])).toEqual({ hovered: false, focused: false });
    expect(run(['focus', 'blur'])).toEqual({ hovered: false, focused: false });
  });

  // #203: × focused its button, the toast left the DOM with it, the blur never reached the
  // list, and every toast still up stayed until closed by hand.
  it('lets go of the focus hold when a toast is closed', () => {
    expect(run(['enter', 'focus', 'dismiss'])).toEqual({ hovered: false, focused: false });
    expect(run(['focus', 'dismiss'])).toEqual({ hovered: false, focused: false });
  });

  it('holds again on the next pointer move or focus after a close', () => {
    expect(run(['focus', 'dismiss', 'enter'])).toEqual({ hovered: true, focused: false });
    expect(run(['focus', 'dismiss', 'focus'])).toEqual({ hovered: false, focused: true });
  });

  it('an empty stack holds nothing', () => {
    expect(run(['enter', 'focus', 'empty'])).toEqual({ hovered: false, focused: false });
  });

  it('keeps the same object when nothing changes (no re-render)', () => {
    const s: StackHold = { hovered: true, focused: false };
    expect(nextStackHold(s, 'enter')).toBe(s);
    expect(nextStackHold(s, 'blur')).toBe(s);
  });
});

describe('toast lifetime', () => {
  it('a sticky toast (a failed deploy) stays until closed; the rest go on their timer', () => {
    expect(ttlFor({ tone: 'err', text: 'shop didn’t deploy', sticky: true })).toBeNull();
    expect(ttlFor({ tone: 'err', text: 'x' })).toBe(7500);
    expect(ttlFor({ tone: 'ok', text: 'x' })).toBe(4200);
    // Time to reach its button.
    expect(ttlFor({ tone: 'ok', text: 'x', action: { label: 'Snapshots', onClick: () => {} } })).toBe(7500);
    // A pending toast keeps its safety timer even if asked to stick.
    expect(ttlFor({ tone: 'pending', text: 'x', sticky: true })).toBeGreaterThan(0);
  });
});

describe('timeLeftAfterStop', () => {
  it('keeps what is left on a pause', () => {
    expect(timeLeftAfterStop(true, 4200, 1000, 4200)).toBe(3200);
    expect(timeLeftAfterStop(true, 4200, 4000, 4200)).toBe(800);
  });
  it("keeps the outcome's own time when a pending toast resolves (Domain saved. stayed 10 min)", () => {
    const outcome = ttlFor({ tone: 'ok', text: 'Domain saved.', sticky: false });
    expect(timeLeftAfterStop(false, 10 * 60_000, 2000, outcome)).toBe(outcome);
    expect(outcome).toBeLessThan(10_000);
  });
});
