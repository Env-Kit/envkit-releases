/**
 * The Share card's start / stop sequencing, kept out of the component so it can
 * be tested without a DOM.
 *
 * A start is one engine promise that can take over a minute (a quick tunnel
 * waits for Cloudflare's edge), so Stop has to work WHILE it is pending — the
 * engine already turns a stop mid-start into a rejected start. What the card
 * must not do is let that start's late outcome (the "stopped before it came up"
 * rejection, or a resolve that raced the stop) flip it back to an error or a
 * busy spinner after the user cancelled. Each start gets a sequence number; a
 * stop detaches the pending one, and a detached start's outcome is ignored.
 */
import type { ShareStartRequest } from '@shared/share-providers';

export type ShareBusy = 'start' | 'stop' | null;

export interface ShareActionDeps {
  start: (request: ShareStartRequest) => Promise<unknown>;
  stop: () => Promise<unknown>;
  setBusy: (busy: ShareBusy) => void;
  setError: (message: string | null) => void;
  describeError: (err: unknown) => string;
  /** A failed stop: shown as a toast, the card state follows the push. */
  onStopError: (message: string) => void;
}

export interface ShareActions {
  run: (request: ShareStartRequest) => Promise<void>;
  stop: () => Promise<void>;
}

/** `deps` is read on every call, so the component can hand over fresh closures. */
export function createShareActions(deps: () => ShareActionDeps): ShareActions {
  let busy: ShareBusy = null;
  let seq = 0;
  const setBusy = (next: ShareBusy): void => {
    busy = next;
    deps().setBusy(next);
  };

  return {
    async run(request) {
      if (busy) return;
      const mine = ++seq;
      setBusy('start');
      deps().setError(null);
      try {
        await deps().start(request);
      } catch (err) {
        if (seq === mine) deps().setError(deps().describeError(err));
      } finally {
        if (seq === mine) setBusy(null);
      }
    },

    async stop() {
      if (busy === 'stop') return;
      // Detach a pending start: its outcome no longer drives the card.
      seq += 1;
      deps().setError(null);
      setBusy('stop');
      try {
        await deps().stop();
      } catch (err) {
        deps().onStopError(deps().describeError(err));
      } finally {
        setBusy(null);
      }
    },
  };
}
