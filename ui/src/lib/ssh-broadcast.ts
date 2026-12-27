/**
 * Servers → SSH → split panes → Broadcast input (MobaXterm's MultiExec): what is typed in one of the
 * receiving panes of a tab is typed in the others too. It can change several servers with one
 * keystroke, so every rule here is a guard:
 *
 * - it is per strip tab (a group of panes) and the user picks the panes; a pane whose session is
 *   tagged like production is never picked for them, and picking one asks first;
 * - it stops by itself when the tab's panes change (split, close, swap in, zoom, a pane picker),
 *   when another tab comes to the front and when the tab leaves this window (torn off);
 * - only panes that are connected right now receive; a pane that dropped is skipped, never queued;
 * - only what the user typed or pasted is sent on: the terminal's own answers (cursor reports,
 *   focus and mouse reports) stay with their pane;
 * - a paste of several lines asks once (in the pane it was pasted in), for every pane.
 *
 * Input goes through the same op as typing (ssh.input per tab): nothing new in envkitd.
 * The store lives in this window only (a torn-off window has its own, and it starts off).
 */

/** The receiving panes (tab ids) of each group that broadcasts. */
const groups = new Map<string, readonly string[]>();
const listeners = new Set<() => void>();
let version = 0;

function changed(): void {
  version++;
  for (const l of [...listeners]) l();
}

export const sshBroadcast = {
  /** Starts (or changes) a group's broadcast; fewer than two panes is no broadcast. */
  start(group: string, targets: readonly string[]): void {
    const unique = [...new Set(targets)];
    if (unique.length < 2) {
      sshBroadcast.stop(group);
      return;
    }
    groups.set(group, unique);
    changed();
  },
  /** Ends a group's broadcast; true when one was on. */
  stop(group: string): boolean {
    if (!groups.delete(group)) return false;
    changed();
    return true;
  },
  /** The group's receiving panes, or null when it doesn't broadcast. */
  targets(group: string): readonly string[] | null {
    return groups.get(group) ?? null;
  },
  /** Every pane `from`'s typing is sent on to (not `from` itself): none unless `from` receives too. */
  mirrorOf(from: string, connected: (tab: string) => boolean): string[] {
    for (const list of groups.values()) {
      if (!list.includes(from)) continue;
      if (!connected(from)) return [];
      return list.filter((x) => x !== from && connected(x));
    }
    return [];
  },
  subscribe(fn: () => void): () => void {
    listeners.add(fn);
    return () => listeners.delete(fn);
  },
  version: () => version,
  /** Tests only. */
  reset(): void {
    groups.clear();
    changed();
  },
};

export interface BroadcastPane {
  tab: string;
  connected: boolean;
  /** Tagged like production (the session's environment tag has "treat like production"). */
  warn: boolean;
}

/** The panes ticked when the dialog opens: every connected one, but none tagged like production. */
export function defaultTargets(list: readonly BroadcastPane[]): string[] {
  return list.filter((p) => p.connected && !p.warn).map((p) => p.tab);
}

/** "All": every connected pane (production ones too; starting then asks). */
export function allTargets(list: readonly BroadcastPane[]): string[] {
  return list.filter((p) => p.connected).map((p) => p.tab);
}

/** The production-like panes among the picked ones: starting asks first when there is any. */
export function productionTargets(list: readonly BroadcastPane[], picked: readonly string[]): string[] {
  return list.filter((p) => p.warn && picked.includes(p.tab)).map((p) => p.tab);
}

/** Whether a pick can start: at least two connected panes. */
export function canStart(list: readonly BroadcastPane[], picked: readonly string[]): boolean {
  return list.filter((p) => p.connected && picked.includes(p.tab)).length >= 2;
}

/**
 * What the broadcast depends on: the panes shown, in order, and the zoomed one. Any change of it
 * stops the broadcast (a ratio change does not).
 */
export function layoutKey(paneTabs: readonly string[], zoom: string | null): string {
  return `${paneTabs.join('\n')}\u0000${zoom ?? ''}`;
}

const PASTE_START = '\x1b[200~';
const PASTE_END = '\x1b[201~';

/**
 * The bytes for another pane: a bracketed paste (the source shell asked for it) loses its markers
 * when the receiving shell didn't ask (they would arrive as junk on the line).
 */
export function forTarget(data: string, targetBracketed: boolean): string {
  if (targetBracketed || !data.includes(PASTE_START)) return data;
  return data.split(PASTE_START).join('').split(PASTE_END).join('');
}

/** Whether a paste is several lines (asked about first; a single trailing line end doesn't count). */
export function isMultiLine(text: string): boolean {
  return /\r?\n./.test(text.replace(/\r?\n$/, ''));
}

/**
 * Whether onData is the user's: `mark()` on a key / text / paste event (before xterm handles it;
 * cleared once the event is over, by `defer`), `run(fn)` around a paste the app types for the
 * user. Output-driven answers (cursor, focus, mouse reports) happen outside both, so never mirror.
 */
export function createUserGate(defer: (fn: () => void) => () => void) {
  let turn = false;
  let cancel: (() => void) | null = null;
  return {
    get active(): boolean {
      return turn;
    },
    mark(): void {
      turn = true;
      cancel?.();
      cancel = defer(() => {
        turn = false;
        cancel = null;
      });
    },
    run(fn: () => void): void {
      const was = turn;
      turn = true;
      try {
        fn();
      } finally {
        turn = was;
      }
    },
    dispose(): void {
      cancel?.();
      cancel = null;
      turn = false;
    },
  };
}
