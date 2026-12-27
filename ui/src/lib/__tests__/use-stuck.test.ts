import { describe, expect, it } from 'vitest';
import { isStuckAtScrollport } from '../use-stuck';

describe('isStuckAtScrollport', () => {
  it('is clear at rest, while the bar still sits in the pane padding', () => {
    expect(isStuckAtScrollport(8, 0)).toBe(false);
    expect(isStuckAtScrollport(20, 0)).toBe(false);
    expect(isStuckAtScrollport(24, 0)).toBe(false);
  });

  it('is stuck once the bar border has reached the scrollport top', () => {
    expect(isStuckAtScrollport(0, 0)).toBe(true);
    expect(isStuckAtScrollport(1, 0)).toBe(true);
    expect(isStuckAtScrollport(1.5, 0)).toBe(false);
    expect(isStuckAtScrollport(80, 80)).toBe(true);
    expect(isStuckAtScrollport(100, 80)).toBe(false);
  });
});
