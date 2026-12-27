import { describe, expect, it } from 'vitest';
import type { SshLayoutDoc } from '@shared/ssh';
import { createLayoutStore, type LayoutChange } from '../ssh-layout-store';
import { emptyLayout, setTitle, splitTab } from '../ssh-layout';

/** A fake envkitd: rev checks like ssh/layout.rs, and a way to change the doc "from another window". */
function daemon() {
  let doc: SshLayoutDoc = emptyLayout();
  const subs = new Set<(d: SshLayoutDoc) => void>();
  const calls: number[] = [];
  const api = {
    layout: async () => doc,
    setLayout: async (d: SshLayoutDoc) => {
      calls.push(d.rev);
      if (d.rev !== doc.rev)
        throw Object.assign(new Error('changed elsewhere'), {
          code: 'CONFLICT',
        });
      doc = { ...d, rev: doc.rev + 1 };
      return doc;
    },
    onLayout: (cb: (d: SshLayoutDoc) => void) => {
      subs.add(cb);
      return () => subs.delete(cb);
    },
  };
  const elsewhere = (f: LayoutChange) => {
    doc = { ...f(doc)!, rev: doc.rev + 1 };
    for (const s of subs) s(doc);
  };
  return { api, calls, elsewhere, doc: () => doc };
}

const tick = () => new Promise((r) => setTimeout(r, 0));

describe('ssh layout store', () => {
  it('shows a change at once and keeps envkitd’s rev', async () => {
    const d = daemon();
    const s = createLayoutStore();
    s.start(d.api);
    await tick();
    const p = s.update((x) => setTitle(x, 't1', 'api'));
    expect(s.get().titles).toEqual({ t1: 'api' });
    await p;
    expect(s.get().rev).toBe(1);
    expect(d.doc().titles).toEqual({ t1: 'api' });
  });

  it('replays a change on the newer doc after a CONFLICT', async () => {
    const d = daemon();
    const s = createLayoutStore();
    s.start(d.api);
    await tick();
    // Another window named t2 and this one hasn't heard yet (the push is late).
    Object.assign(d.doc(), { rev: 7, titles: { t2: 'db' } });
    await s.update((x) => splitTab(x, ['t1', 't2'], 't1', 'row', 't3'));
    expect(d.calls).toEqual([0, 7]);
    expect(d.doc().titles).toEqual({ t2: 'db' });
    expect(d.doc().groups[0].tree).toEqual({
      dir: 'row',
      ratio: 0.5,
      a: { pane: 't1' },
      b: { pane: 't3' },
    });
    expect(s.get()).toEqual(d.doc());
  });

  it('follows pushes from other windows, but not older ones', async () => {
    const d = daemon();
    const s = createLayoutStore();
    s.start(d.api);
    await tick();
    d.elsewhere((x) => setTitle(x, 't1', 'web'));
    expect(s.get()).toMatchObject({ rev: 1, titles: { t1: 'web' } });
    // A late push of an older doc changes nothing.
    let push: ((x: SshLayoutDoc) => void) | null = null;
    d.api.onLayout = (cb) => ((push = cb), () => true);
    s.start(d.api);
    await tick();
    push!({ ...emptyLayout(), rev: 0 });
    expect(s.get()).toMatchObject({ rev: 1, titles: { t1: 'web' } });
  });

  it('sends changes one at a time, in order', async () => {
    const d = daemon();
    const s = createLayoutStore();
    s.start(d.api);
    await tick();
    await Promise.all([s.update((x) => setTitle(x, 't1', 'a')), s.update((x) => setTitle(x, 't2', 'b')), s.update((x) => setTitle(x, 't1', 'c'))]);
    expect(d.calls).toEqual([0, 1, 2]);
    expect(s.get().titles).toEqual({ t1: 'c', t2: 'b' });
  });

  it('works in the window alone without the ops', async () => {
    const s = createLayoutStore();
    s.start(undefined);
    await s.update((x) => setTitle(x, 't1', 'solo'));
    expect(s.get().titles).toEqual({ t1: 'solo' });
  });

  it('gives envkitd’s doc back when a change is refused', async () => {
    const d = daemon();
    d.api.setLayout = async () => {
      throw Object.assign(new Error('A tab can be split into at most 6 panes.'), { code: 'LIMIT' });
    };
    const s = createLayoutStore();
    s.start(d.api);
    await tick();
    await expect(s.update((x) => setTitle(x, 't1', 'x'))).rejects.toMatchObject({ code: 'LIMIT' });
    expect(s.get().titles).toEqual({});
  });
});
