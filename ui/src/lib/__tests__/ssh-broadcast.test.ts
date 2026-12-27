import { afterEach, describe, expect, it, vi } from 'vitest';
import { allTargets, canStart, createUserGate, defaultTargets, forTarget, isMultiLine, layoutKey, productionTargets, sshBroadcast, type BroadcastPane } from '../ssh-broadcast';

const PANES: BroadcastPane[] = [
  { tab: 'a', connected: true, warn: false },
  { tab: 'b', connected: true, warn: false },
  { tab: 'prod', connected: true, warn: true },
  { tab: 'down', connected: false, warn: false },
];

afterEach(() => sshBroadcast.reset());

describe('broadcast store', () => {
  it('sends what a receiving pane types to the other connected receivers only', () => {
    sshBroadcast.start('g1', ['a', 'b', 'down']);
    const up = (x: string) => x !== 'down';
    expect(sshBroadcast.mirrorOf('a', up)).toEqual(['b']);
    expect(sshBroadcast.mirrorOf('b', up)).toEqual(['a']);
  });

  it('never types into a pane that is not connected, and stops mirroring from one', () => {
    sshBroadcast.start('g1', ['a', 'b']);
    expect(sshBroadcast.mirrorOf('a', (x) => x !== 'b')).toEqual([]);
    // The source dropped: its keys go nowhere else.
    expect(sshBroadcast.mirrorOf('a', (x) => x !== 'a')).toEqual([]);
  });

  it('a pane that does not receive types only into itself', () => {
    sshBroadcast.start('g1', ['a', 'b']);
    expect(sshBroadcast.mirrorOf('c', () => true)).toEqual([]);
  });

  it('is per group: another tab is untouched', () => {
    sshBroadcast.start('g1', ['a', 'b']);
    sshBroadcast.start('g2', ['x', 'y']);
    expect(sshBroadcast.mirrorOf('x', () => true)).toEqual(['y']);
    expect(sshBroadcast.stop('g1')).toBe(true);
    expect(sshBroadcast.targets('g1')).toBeNull();
    expect(sshBroadcast.targets('g2')).toEqual(['x', 'y']);
    expect(sshBroadcast.mirrorOf('a', () => true)).toEqual([]);
  });

  it('fewer than two panes is no broadcast; stop says whether one was on', () => {
    sshBroadcast.start('g1', ['a', 'a']);
    expect(sshBroadcast.targets('g1')).toBeNull();
    expect(sshBroadcast.stop('g1')).toBe(false);
  });

  it('tells subscribers about every change', () => {
    const fn = vi.fn();
    const off = sshBroadcast.subscribe(fn);
    const v = sshBroadcast.version();
    sshBroadcast.start('g1', ['a', 'b']);
    sshBroadcast.stop('g1');
    sshBroadcast.stop('g1'); // already off: no change
    expect(fn).toHaveBeenCalledTimes(2);
    expect(sshBroadcast.version()).toBe(v + 2);
    off();
  });
});

describe('picking panes', () => {
  it('ticks every connected pane but the production-like ones', () => {
    expect(defaultTargets(PANES)).toEqual(['a', 'b']);
  });

  it('"All" takes production too (then starting asks), never a pane that is down', () => {
    expect(allTargets(PANES)).toEqual(['a', 'b', 'prod']);
    expect(productionTargets(PANES, allTargets(PANES))).toEqual(['prod']);
    expect(productionTargets(PANES, defaultTargets(PANES))).toEqual([]);
  });

  it('needs two connected panes', () => {
    expect(canStart(PANES, ['a'])).toBe(false);
    expect(canStart(PANES, ['a', 'down'])).toBe(false);
    expect(canStart(PANES, ['a', 'prod'])).toBe(true);
  });
});

describe('what stops it', () => {
  it('a change of the panes or the zoom changes the key; the same layout does not', () => {
    const base = layoutKey(['a', 'b'], null);
    expect(layoutKey(['a', 'b'], null)).toBe(base);
    expect(layoutKey(['a', 'b', 'c'], null)).not.toBe(base); // split
    expect(layoutKey(['a'], null)).not.toBe(base); // closed
    expect(layoutKey(['b', 'a'], null)).not.toBe(base); // swapped
    expect(layoutKey(['a', 'b'], 'a')).not.toBe(base); // zoomed: the others are hidden
  });
});

describe('bytes for another pane', () => {
  it('drops bracketed-paste markers for a shell that did not ask for them', () => {
    const pasted = '\x1b[200~ls -la\x1b[201~';
    expect(forTarget(pasted, false)).toBe('ls -la');
    expect(forTarget(pasted, true)).toBe(pasted);
    expect(forTarget('x', false)).toBe('x');
    // An arrow key is not a paste.
    expect(forTarget('\x1b[A', false)).toBe('\x1b[A');
  });

  it('asks about several lines, not one line with its Enter', () => {
    expect(isMultiLine('ls\n')).toBe(false);
    expect(isMultiLine('ls\r\n')).toBe(false);
    expect(isMultiLine('ls\npwd')).toBe(true);
    expect(isMultiLine('ls\r\npwd\r\n')).toBe(true);
  });
});

describe('the user gate', () => {
  it('a key marks the turn until the event is over; output-driven data is not the user\'s', () => {
    let later: (() => void) | null = null;
    const gate = createUserGate((fn) => {
      later = fn;
      return () => (later = null);
    });
    expect(gate.active).toBe(false); // a cursor report from the program
    gate.mark();
    expect(gate.active).toBe(true); // xterm's onData in the same keydown
    (later as (() => void) | null)?.();
    expect(gate.active).toBe(false); // a write's answer afterwards
  });

  it('a paste the app types for the user counts, only while it runs', () => {
    const gate = createUserGate(() => () => {});
    const seen: boolean[] = [];
    gate.run(() => seen.push(gate.active));
    expect(seen).toEqual([true]);
    expect(gate.active).toBe(false);
  });

  it('a second key restarts the turn; dispose ends it', () => {
    const cancels: number[] = [];
    let n = 0;
    const gate = createUserGate(() => {
      const id = ++n;
      return () => cancels.push(id);
    });
    gate.mark();
    gate.mark();
    expect(cancels).toEqual([1]);
    gate.dispose();
    expect(cancels).toEqual([1, 2]);
    expect(gate.active).toBe(false);
  });
});
