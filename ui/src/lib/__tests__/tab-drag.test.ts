// Tab drags between windows (lib/tab-drag.ts): the shell's ghost starts the first time the tab
// leaves its window, follows out/in, and ends once; the page's own ghost shows only where the
// shell has none. A drag that ends while the ghost window is being built closes it then.
import { describe, expect, it } from 'vitest';
import { ghostDrag, overFor, type GhostApi } from '../tab-drag';
import type { TabDragStart } from '@shared/tab-drag';

const START: TabDragStart = { kind: 'files', name: 'web-1', hintNew: 'new', hintMove: 'move', theme: 'dark', rtl: false };

function fakeApi(answer: number | null | 'fail' = 7) {
  const calls: string[] = [];
  let resolve: (v: number | null) => void = () => {};
  let reject: (e: unknown) => void = () => {};
  const api: GhostApi = {
    start: (s) => {
      calls.push(`start:${s.kind}:${s.name}`);
      return new Promise<number | null>((res, rej) => {
        resolve = res;
        reject = rej;
      });
    },
    out: async (id, out) => void calls.push(`out:${id}:${out}`),
    end: async (id) => void calls.push(`end:${id}`),
  };
  const answerNow = () => (answer === 'fail' ? reject(new Error('no')) : resolve(answer));
  return { api, calls, answerNow };
}

const flush = () => new Promise((r) => setTimeout(r, 0));

describe('tab drag ghost', () => {
  it('opens nothing for a drag along the strip', () => {
    const { api, calls } = fakeApi();
    const g = ghostDrag(api, () => START);
    g.setOut(false);
    g.setOut(false);
    g.end();
    expect(calls).toEqual([]);
    expect(g.pageGhost).toBe(false);
  });

  it('starts once when the tab first leaves, then follows out and in, and ends once', async () => {
    const { api, calls, answerNow } = fakeApi(7);
    const lives: boolean[] = [];
    const g = ghostDrag(api, () => START, (l) => lives.push(l));
    g.setOut(true);
    g.setOut(true);
    expect(calls).toEqual(['start:files:web-1']);
    // While the window is built the page draws nothing either (never two ghosts).
    expect(g.live).toBe(false);
    expect(g.pageGhost).toBe(false);
    answerNow();
    await flush();
    expect(g.live).toBe(true);
    expect(lives).toEqual([true]);
    g.setOut(false);
    g.setOut(false);
    g.setOut(true);
    g.end();
    g.end();
    await flush();
    expect(calls).toEqual(['start:files:web-1', 'out:7:false', 'out:7:true', 'end:7']);
  });

  it('sends the side the pointer is on when the ghost comes up', async () => {
    const { api, calls, answerNow } = fakeApi(3);
    const g = ghostDrag(api, () => START);
    g.setOut(true);
    g.setOut(false); // back in while the window was being built
    answerNow();
    await flush();
    expect(calls).toEqual(['start:files:web-1', 'out:3:false']);
  });

  it('closes a ghost that came up after the drag ended', async () => {
    const { api, calls, answerNow } = fakeApi(9);
    const g = ghostDrag(api, () => START);
    g.setOut(true);
    g.end();
    answerNow();
    await flush();
    expect(calls).toEqual(['start:files:web-1', 'end:9']);
    expect(g.live).toBe(false);
  });

  it('falls back to the page ghost where the shell has none', async () => {
    for (const answer of [null, 'fail'] as const) {
      const { api, answerNow } = fakeApi(answer);
      const lives: boolean[] = [];
      const g = ghostDrag(api, () => START, (l) => lives.push(l));
      g.setOut(true);
      answerNow();
      await flush();
      expect(g.pageGhost).toBe(true);
      expect(g.live).toBe(false);
      expect(lives).toEqual([false]);
    }
    const none = ghostDrag(null, () => START);
    none.setOut(true);
    expect(none.pageGhost).toBe(true);
  });

  it('a window only marks drops of its own kind', () => {
    expect(overFor('files', { kind: 'files', x: 1, y: 2 })).toEqual({ kind: 'files', x: 1, y: 2 });
    expect(overFor('files', { kind: 'ssh', x: 1, y: 2 })).toBeNull();
    expect(overFor('ssh', null)).toBeNull();
  });
});
