import { describe, expect, it } from 'vitest';
import { BOTS, NOT_IN_NEW_APP_BOTS, rosterFor } from '../bots';

// The new app offered Detective with a Run button and
// the daemon answered "Error occurred in handler for 'envkit:aiops:start': Error: Detective isn't
// available in this build of EnvKit yet."
describe('bot roster per shell', () => {
  it('shows the bots the new app cannot run as coming soon, there only', () => {
    const ready = (newApp: boolean) => rosterFor(newApp).filter((b) => !b.soon).map((b) => b.id);
    expect(ready(true)).toEqual(['doctor', 'packer']);
    expect(ready(false)).toEqual(['detective', 'doctor', 'packer']);
    expect(rosterFor(true).find((b) => b.id === 'detective')?.soon).toBe(true);
    expect(NOT_IN_NEW_APP_BOTS).toEqual(['detective']);
  });

  it('leaves the shared roster untouched', () => {
    rosterFor(true);
    expect(BOTS.find((b) => b.id === 'detective')?.soon).toBeUndefined();
  });
});
