import { describe, expect, it } from 'vitest';
import { installWindowHiddenBridge } from '../window-hidden';

/** A document-like target whose real `hidden` stays false, as with backgroundThrottling off. */
function fakeDoc() {
  class FakeDoc extends EventTarget {
    get hidden() {
      return false;
    }
    get visibilityState() {
      return 'visible';
    }
  }
  return new FakeDoc() as unknown as Document;
}

function channel() {
  let cb: ((hidden: boolean) => void) | null = null;
  return {
    subscribe: (c: (hidden: boolean) => void) => {
      cb = c;
      return () => (cb = null);
    },
    send: (hidden: boolean) => cb?.(hidden),
  };
}

describe('installWindowHiddenBridge', () => {
  it('makes document.hidden follow main while minimized and fires visibilitychange once per change', () => {
    const doc = fakeDoc();
    const ch = channel();
    const events: boolean[] = [];
    doc.addEventListener('visibilitychange', () => events.push(doc.hidden));
    installWindowHiddenBridge(ch.subscribe, doc);

    ch.send(true);
    expect(doc.hidden).toBe(true);
    expect(doc.visibilityState).toBe('hidden');
    ch.send(true); // minimize then hide to tray: no second event
    ch.send(false);
    expect(doc.hidden).toBe(false);
    expect(doc.visibilityState).toBe('visible');
    expect(events).toEqual([true, false]);
  });

  it('does nothing without the preload channel (older preload, other windows)', () => {
    const doc = fakeDoc();
    expect(() => installWindowHiddenBridge(undefined, doc)()).not.toThrow();
    expect(doc.hidden).toBe(false);
  });
});
