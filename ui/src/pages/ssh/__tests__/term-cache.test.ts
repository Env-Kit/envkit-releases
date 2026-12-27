import { describe, expect, it, vi } from 'vitest';
import { createTermCache, type CachedSession } from '../term-cache';
import { tabMemo } from '@/lib/ssh-tab-memo';

/** A fake element: where it sits now. */
interface El {
  parent: string | null;
  remove: () => void;
}
const host = (name: string) => ({ appendChild: (el: El) => void (el.parent = name) }) as unknown as HTMLElement;

type View = { name: string; got: string[] };
class Session implements CachedSession<View> {
  bound: View | null = null;
  disposed = false;
  dead = false;
  kept: string[] = [];
  bind(v: View | null) {
    this.bound = v;
    if (v) v.got.push(...this.kept.splice(0));
  }
  dispose() {
    this.disposed = true;
  }
  /** Output or an event from the stream. */
  event(e: string) {
    if (this.bound) this.bound.got.push(e);
    else this.kept.push(e);
  }
}

function setup() {
  const made: El[] = [];
  const cache = createTermCache<View, Session>({
    makeElement: () => {
      const el: El = { parent: null, remove: () => void (el.parent = null) };
      made.push(el);
      return el as unknown as HTMLElement;
    },
    park: (el) => void ((el as unknown as El).parent = 'lot'),
  });
  const sessions: Session[] = [];
  // Stands for openSession: one xterm and one ssh_attach per call.
  const create = vi.fn(async () => {
    const s = new Session();
    sessions.push(s);
    return s;
  });
  return { cache, made, sessions, create };
}
const tick = () => new Promise((r) => setTimeout(r, 0));
const view = (name: string): View => ({ name, got: [] });

describe('kept terminals', () => {
  it('switching tabs or pages and back reuses the terminal: one xterm, one attach', async () => {
    const { cache, made, sessions, create } = setup();
    const a = view('a1');
    cache.mount('t1', host('pane'), a, create);
    await tick();
    expect(sessions[0].bound).toBe(a);
    // Another tab in front (or another page): the view unmounts, the terminal is parked.
    cache.unmount('t1', a);
    expect(made[0].parent).toBe('lot');
    expect(sessions[0].bound).toBeNull();
    expect(sessions[0].disposed).toBe(false);
    // Back: the same element moves into the new view at once.
    const b = view('a2');
    cache.mount('t1', host('pane-again'), b, create);
    expect(create).toHaveBeenCalledTimes(1);
    expect(made).toHaveLength(1);
    expect(made[0].parent).toBe('pane-again');
    expect(sessions[0].bound).toBe(b);
  });

  it('what arrived while parked goes to the next view', async () => {
    const { cache, sessions, create } = setup();
    const a = view('a');
    cache.mount('t1', host('pane'), a, create);
    await tick();
    cache.unmount('t1', a);
    sessions[0].event('cwd /srv');
    sessions[0].event('state connected');
    const b = view('b');
    cache.mount('t1', host('pane'), b, create);
    expect(b.got).toEqual(['cwd /srv', 'state connected']);
    expect(a.got).toEqual([]);
  });

  it('a late unmount of an older view leaves the new one', async () => {
    const { cache, sessions, create } = setup();
    const a = view('a');
    const b = view('b');
    cache.mount('t1', host('one'), a, create);
    cache.mount('t1', host('two'), b, create);
    await tick();
    cache.unmount('t1', a);
    expect(sessions[0].bound).toBe(b);
    expect(create).toHaveBeenCalledTimes(1);
  });

  it('a closed tab takes its terminal; an ended stream makes a new one', async () => {
    const { cache, made, sessions, create } = setup();
    const a = view('a');
    cache.mount('t1', host('pane'), a, create);
    cache.mount('t2', host('pane2'), view('x'), create);
    await tick();
    cache.unmount('t1', a);
    cache.prune(['t2']);
    expect(sessions[0].disposed).toBe(true);
    expect(made[0].parent).toBeNull();
    expect(cache.has('t1')).toBe(false);
    expect(cache.has('t2')).toBe(true);
    // t2's stream ended (another window took it): the next view attaches again.
    sessions[1].dead = true;
    cache.mount('t2', host('pane2'), view('y'), create);
    await tick();
    expect(sessions[1].disposed).toBe(true);
    expect(create).toHaveBeenCalledTimes(3);
  });

  it('closed before the terminal was ready: it is disposed when it arrives', async () => {
    const { cache, sessions, create } = setup();
    cache.mount('t1', host('pane'), view('a'), create);
    cache.dispose('t1');
    await tick();
    expect(sessions[0].disposed).toBe(true);
  });
});

describe('tabMemo', () => {
  it('keeps a value per open tab and drops closed tabs', () => {
    let notify = () => {};
    let open = ['t1', 't2'];
    const m = tabMemo<number>((l) => ((notify = l), () => {}), () => open);
    m.set('t1', 1);
    m.set('t2', 2);
    open = ['t2'];
    notify();
    expect(m.get('t1')).toBeUndefined();
    expect(m.get('t2')).toBe(2);
  });
});
