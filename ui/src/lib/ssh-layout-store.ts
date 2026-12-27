/**
 * Servers → SSH: the tab layout (split panes, tab names) as the window sees it, kept in step with
 * envkitd's doc (ssh.layout / ssh.setLayout and the `servers.sshLayout` push).
 *
 * A change shows at once (optimistic) and is sent made on the last doc envkitd confirmed. When
 * another window changed the doc first (CONFLICT), the doc is read again and the same change is
 * applied to it, up to three times. Changes go out one at a time, in order. Without the ops (an
 * older envkitd, the dev preview) the layout lives in this window only.
 */
import { useSyncExternalStore } from 'react';
import type { SshAPI, SshLayoutDoc } from '@shared/ssh';
import { emptyLayout, setTitle } from './ssh-layout';

type Api = Pick<SshAPI, 'layout' | 'setLayout' | 'onLayout'>;
export type LayoutChange = (doc: SshLayoutDoc) => SshLayoutDoc | null;

const isConflict = (e: unknown) => !!e && typeof e === 'object' && (e as { code?: unknown }).code === 'CONFLICT';

export function createLayoutStore() {
  let api: Api | null = null;
  /** What the window draws. */
  let shown: SshLayoutDoc = emptyLayout();
  /** envkitd's last doc. */
  let confirmed: SshLayoutDoc = shown;
  let pending = 0;
  let queue: Promise<void> = Promise.resolve();
  const listeners = new Set<() => void>();

  const show = (d: SshLayoutDoc) => {
    if (d === shown) return;
    shown = d;
    for (const l of listeners) l();
  };
  /** A doc from envkitd: newer than what we have, and nothing of ours is on the way. */
  const adopt = (d: SshLayoutDoc) => {
    if (!d || typeof d !== 'object' || !Array.isArray(d.groups)) return;
    if (d.rev < confirmed.rev) return;
    confirmed = {
      rev: d.rev,
      groups: d.groups,
      windows: d.windows ?? {},
      titles: d.titles ?? {},
    };
    if (pending === 0) show(confirmed);
  };

  async function send(change: LayoutChange): Promise<void> {
    if (!api?.setLayout) return;
    let base = confirmed;
    for (let attempt = 0; ; attempt++) {
      const next = change(base);
      if (!next) return;
      try {
        adopt(await api.setLayout({ ...next, rev: base.rev }));
        return;
      } catch (e) {
        if (!isConflict(e) || attempt >= 2 || !api.layout) throw e;
        base = await api.layout();
        if (base.rev >= confirmed.rev) confirmed = base;
      }
    }
  }

  return {
    get: () => shown,
    subscribe(l: () => void): () => void {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    /** Reads envkitd's doc and follows its pushes; returns the stop. */
    start(a: Api | null | undefined): () => void {
      api = a ?? null;
      if (!api?.layout) return () => {};
      void api
        .layout()
        .then(adopt)
        .catch(() => {});
      const off = api.onLayout?.(adopt);
      return () => off?.();
    },
    /** Applies a change here at once and sends it; rejects (and the window shows envkitd's doc again) when it can't be stored. */
    update(change: LayoutChange): Promise<void> {
      const local = change(shown);
      if (!local) return Promise.resolve();
      show(local);
      if (!api?.setLayout) {
        confirmed = local;
        return Promise.resolve();
      }
      pending++;
      const run = queue.then(() => send(change));
      queue = run.then(
        () => {},
        () => {},
      );
      return run.then(
        () => {
          if (--pending === 0) show(confirmed);
        },
        (e) => {
          if (--pending === 0) show(confirmed);
          throw e;
        },
      );
    },
    /** Tests: back to an empty doc and no envkitd. */
    reset(): void {
      api = null;
      pending = 0;
      queue = Promise.resolve();
      confirmed = emptyLayout();
      show(confirmed);
    },
  };
}

export const sshLayout = createLayoutStore();

export function useSshLayout(): SshLayoutDoc {
  return useSyncExternalStore(sshLayout.subscribe, sshLayout.get, sshLayout.get);
}

/** A name of the user's for a tab (empty: the session's name again); every window sees it. */
export function renameTab(tab: string, title: string): Promise<void> {
  return sshLayout.update((d) => setTitle(d, tab, title));
}
