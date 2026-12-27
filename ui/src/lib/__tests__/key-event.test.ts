import { describe, expect, it } from 'vitest';
import { routeAppShortcut } from '../app-shortcuts';
import { filesCommandFor } from '../files';
import { commandFor, isTypeAhead } from '../sftp';
import { isBroadcastKey, paneCommand } from '../terminal-keys';

/**
 * "Cannot read properties of undefined (reading 'length')".
 * Picking an autofill suggestion sends a keydown that is a plain Event: no key, no modifiers.
 */
describe('a keydown without a key', () => {
  const e = new Event('keydown') as unknown as KeyboardEvent;

  it('is no shortcut anywhere', () => {
    for (const mac of [true, false]) {
      expect(routeAppShortcut(e, { mac })).toBeNull();
      expect(paneCommand(e, mac)).toBeNull();
      expect(isBroadcastKey(e, mac)).toBe(false);
      expect(filesCommandFor(e, mac)).toBeNull();
      expect(commandFor(e, mac)).toBeNull();
    }
    expect(isTypeAhead(e)).toBe(false);
  });
});
