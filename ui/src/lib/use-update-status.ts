import { useEffect, useState } from 'react';
import { envkit } from '@/lib/envkit';
import type { UpdateStatus } from '@shared/ipc';

/**
 * One shared subscription to the updater's status stream.
 *
 * Two surfaces now read it — the titlebar chip and the update dialog — and they
 * must agree: a chip showing "ready to install" while the dialog thinks the
 * download is still running is worse than either alone. So the IPC listener and
 * the initial `update.current()` call live here once, at module scope, and
 * components subscribe to the cached snapshot.
 *
 * Deliberately NOT a store of the dialog's own state: `dismissed` /
 * `backgrounded` / `engaged` stay local to the dialog, which is exactly what
 * makes the chip sticky — dismissing the dialog cannot take the chip with it.
 */
export interface UpdateSnapshot {
  /** The running app version, for the "old → new" pill. */
  current: string;
  status: UpdateStatus | null;
  /** False when this build/platform has no update feed (unpackaged dev runs). */
  supported: boolean;
  /**
   * The user actively opted into this update (pressed Download). Shared rather
   * than dialog-local because a FAILURE after opting in must be surfaced by both
   * surfaces — a passive background check that errors stays quiet, but one the
   * user asked for must not silently vanish. Without this the chip hides on
   * `error` and a backgrounded dialog stays hidden, so an opted-in download that
   * fails disappears until relaunch.
   */
  engaged: boolean;
}

let snapshot: UpdateSnapshot = {
  current: '',
  status: null,
  supported: false,
  engaged: false,
};
const listeners = new Set<(s: UpdateSnapshot) => void>();
let started = false;

function publish(next: UpdateSnapshot): void {
  snapshot = next;
  for (const listener of listeners) listener(next);
}

function start(): void {
  if (started) return;
  started = true;
  void envkit.update
    .current()
    .then((c) =>
      publish({ ...snapshot, current: c.version, status: c.status, supported: c.supported }),
    )
    .catch(() => {});
  envkit.update.onStatus((status) => publish({ ...snapshot, status }));
}

/** Record whether the user opted into (or stepped away from) this update. */
export function setUpdateEngaged(engaged: boolean): void {
  if (snapshot.engaged !== engaged) publish({ ...snapshot, engaged });
}

export function useUpdateStatus(): UpdateSnapshot {
  const [value, setValue] = useState(snapshot);

  useEffect(() => {
    start();
    listeners.add(setValue);
    // A late subscriber (the dialog mounts after the chip) must not sit on the
    // initial empty snapshot until the next push.
    setValue(snapshot);
    return () => {
      listeners.delete(setValue);
    };
  }, []);

  return value;
}
