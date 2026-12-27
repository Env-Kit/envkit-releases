/**
 * Servers → SSH: each tab's terminal outlives its view. Switching to another tab, or leaving the
 * Servers page, unmounts the view (only the tab in front is drawn); before, that disposed the
 * xterm and detached, and coming back attached again: the whole scrollback (up to 1 MiB) was
 * replayed into a new terminal, the screen redrawn from the start.
 *
 * Now the terminal (xterm, its addons, the attach stream) is kept here per tab while the tab is
 * open. A view mounts it by moving its element into the view; unmounting parks the element in a
 * hidden holder (`display: none`: xterm stops drawing, output still goes into its buffer and is
 * acknowledged). Events that arrive while no view shows the tab are kept and handed to the next
 * view. A terminal goes when its tab closes or leaves the open tabs, or when its stream ended
 * (another window took the tab, the engine restarted): the next view attaches again.
 */

/** What a cached terminal needs from the cache. */
export interface CachedSession<V> {
  /** The view showing the terminal now (null: parked). */
  bind(view: V | null): void;
  dispose(): void;
  /** The stream ended: the next view makes a new one. */
  readonly dead: boolean;
}

interface Entry<V, S extends CachedSession<V>> {
  el: HTMLElement;
  view: V | null;
  session: S | null;
  gone: boolean;
}

export interface CacheDeps {
  /** A new element for a terminal to open into. */
  makeElement: () => HTMLElement;
  /** Where an element waits while no view shows it. */
  park: (el: HTMLElement) => void;
}

const domDeps: CacheDeps = {
  makeElement: () => {
    const el = document.createElement('div');
    el.className = 'ssh-term-el';
    return el;
  },
  park: (el) => {
    let lot = document.getElementById('ssh-term-lot');
    if (!lot) {
      lot = document.createElement('div');
      lot.id = 'ssh-term-lot';
      lot.setAttribute('aria-hidden', 'true');
      lot.style.display = 'none';
      document.body.appendChild(lot);
    }
    lot.appendChild(el);
  },
};

/** Every cache made (one per window page in practice), for disposeKeptTerminal. */
const caches: { dispose: (tab: string) => void }[] = [];

/** A tab that left this window (moved to another one): its kept terminal and stream go here. */
export function disposeKeptTerminal(tab: string): void {
  for (const c of caches) c.dispose(tab);
}

export function createTermCache<V, S extends CachedSession<V>>(deps: CacheDeps = domDeps) {
  const entries = new Map<string, Entry<V, S>>();

  const drop = (tab: string) => {
    const e = entries.get(tab);
    if (!e) return;
    entries.delete(tab);
    e.gone = true;
    e.session?.dispose();
    e.el.remove();
  };

  caches.push({ dispose: drop });
  return {
    /**
     * Shows `tab`'s terminal in `host` for `view`: the kept one, else a new one from `create`
     * (which opens it into the element it is given). Returns the element.
     */
    mount(tab: string, host: HTMLElement, view: V, create: (el: HTMLElement) => Promise<S>): HTMLElement {
      const old = entries.get(tab);
      if (old?.session?.dead) drop(tab);
      let e = entries.get(tab);
      if (!e) {
        const entry: Entry<V, S> = { el: deps.makeElement(), view: null, session: null, gone: false };
        entries.set(tab, entry);
        void create(entry.el).then(
          (s) => {
            if (entry.gone) return s.dispose();
            entry.session = s;
            s.bind(entry.view);
          },
          () => {
            if (entries.get(tab) === entry) entries.delete(tab);
          },
        );
        e = entry;
      }
      host.appendChild(e.el);
      e.view = view;
      e.session?.bind(view);
      return e.el;
    },
    /** The view goes away: the terminal is parked (it keeps its stream and its buffer). */
    unmount(tab: string, view: V): void {
      const e = entries.get(tab);
      if (!e || e.view !== view) return;
      e.view = null;
      e.session?.bind(null);
      deps.park(e.el);
    },
    /** The tab closed: its terminal and stream go. */
    dispose: drop,
    /** Terminals of tabs that are not open any more go. */
    prune(open: Iterable<string>): void {
      const keep = new Set(open);
      for (const tab of [...entries.keys()]) if (!keep.has(tab)) drop(tab);
    },
    has: (tab: string) => entries.has(tab),
    session: (tab: string): S | null => entries.get(tab)?.session ?? null,
  };
}
