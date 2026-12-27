/**
 * What the "Switch to <version>" button on a service page has to do.
 *
 * Not every bundled service owns a process. Adminer, phpMyAdmin, Node.js, Go,
 * Bun, Deno and Python are files on disk plus a PATH entry — they have no entry
 * in `BUNDLED_RUNTIME` and nothing to start or stop. For those, switching the
 * active version is purely a manifest change (`services.setActive`).
 *
 * The page used to demand a runtime before doing anything, so the switch threw
 * "service not found" before `setActive` ever ran and NONE of those services
 * could have their version switched from the UI at all (envkit-releases #125:
 * a second Adminer version showed up in the dropdown and the button only ever
 * produced an error).
 */
export type VersionSwitchPlan = {
  /** Repoint the manifest at the selected version. */
  setActive: boolean;
  /** Stop, then start — the runtime is up and must come back on the new version. */
  restart: boolean;
  /** Start a runtime that was not running. */
  start: boolean;
};

export function planVersionSwitch(opts: {
  /** Runtime service name, or undefined for a service with no process. */
  runtime: string | undefined;
  /** Is the SELECTED version already the active one? */
  active: boolean;
  /** Is the runtime currently running? */
  running: boolean;
}): VersionSwitchPlan {
  const setActive = !opts.active;
  if (!opts.runtime) {
    // Nothing to stop or start — the manifest change IS the switch.
    return { setActive, restart: false, start: false };
  }
  // A running runtime still points at the OLD version's binary, so it has to be
  // cycled; a stopped one is simply started on the version we just selected.
  const restart = opts.running && !opts.active;
  return { setActive, restart, start: !restart && !opts.running };
}
