import { describe, expect, it } from 'vitest';
import { attachScrollMemory, type ScrollPane } from '../scroll-memory';

/** A stand-in for `<main>`: scroll() moves it and fires the listeners. */
function pane(top = 0) {
  const listeners = new Set<() => void>();
  const p: ScrollPane & { scroll(to: number): void } = {
    scrollTop: top,
    addEventListener: (_t, fn) => void listeners.add(fn),
    removeEventListener: (_t, fn) => void listeners.delete(fn),
    scroll(to) {
      p.scrollTop = to;
      listeners.forEach((fn) => fn());
    },
  };
  return p;
}

describe('attachScrollMemory', () => {
  // #195: "When you go into a site, and then return, the Sites list is at the top again."
  it('puts the Sites list back where it was after opening a site', () => {
    const store = new Map<string, number>();
    const main = pane();
    const detach = attachScrollMemory(main, 'sites', true, store);
    main.scroll(1840);
    detach();

    // The site page is shorter: the pane clamps, and comes back near the top.
    main.scroll(300);
    main.scroll(0);

    attachScrollMemory(main, 'sites', true, store);
    expect(main.scrollTop).toBe(1840);
  });

  it('leaves the pane alone when nothing was saved yet', () => {
    const main = pane(120);
    attachScrollMemory(main, 'sites', true, new Map());
    expect(main.scrollTop).toBe(120);
  });

  it('does not restore on a re-attach within the same visit', () => {
    const store = new Map([['sites', 900]]);
    const main = pane(40);
    attachScrollMemory(main, 'sites', false, store);
    expect(main.scrollTop).toBe(40);
  });

  it('keeps pages apart', () => {
    const store = new Map<string, number>();
    const main = pane();
    const detach = attachScrollMemory(main, 'sites', true, store);
    main.scroll(500);
    detach();
    attachScrollMemory(main, 'logs', true, store);
    expect(main.scrollTop).toBe(500 /* unchanged: no position saved for logs */);
    expect(store.get('logs')).toBeUndefined();
  });
});
