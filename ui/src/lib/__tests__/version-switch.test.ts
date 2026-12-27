import { describe, expect, it } from 'vitest';
import { planVersionSwitch } from '../version-switch';

/**
 * envkit-releases #125 — "adminer - installing new version":
 *
 *   "Now adminer 6.0.2 shows up in the dropdown as (adminer 6.0.2 installed),
 *    but when i select it and click "Switch to 6.0.2" i get an error."
 *
 * Adminer has no BUNDLED_RUNTIME entry (it is a PHP file served by nginx, not a
 * process), and the handler demanded a runtime before anything else — so it
 * threw "service not found" before `services.setActive` ran. The same held for
 * phpMyAdmin, Node.js, Go, Bun, Deno and Python: none of them could have their
 * active version switched from the UI.
 */
describe('planVersionSwitch', () => {
  it('switches a runtime-less service by manifest alone (#125)', () => {
    expect(planVersionSwitch({ runtime: undefined, active: false, running: false })).toEqual({
      setActive: true,
      restart: false,
      start: false,
    });
  });

  it('never tries to start a process for a runtime-less service', () => {
    // `runtimeStatus(status, runtime ?? id)` can report anything for an id that
    // has no runtime row; the plan must still not reach service.start/stop.
    const plan = planVersionSwitch({ runtime: undefined, active: false, running: true });
    expect(plan.restart).toBe(false);
    expect(plan.start).toBe(false);
    expect(plan.setActive).toBe(true);
  });

  it('cycles a running runtime onto the newly selected version', () => {
    expect(planVersionSwitch({ runtime: 'php-fpm', active: false, running: true })).toEqual({
      setActive: true,
      restart: true,
      start: false,
    });
  });

  it('starts a stopped runtime after repointing it', () => {
    expect(planVersionSwitch({ runtime: 'mysql', active: false, running: false })).toEqual({
      setActive: true,
      restart: false,
      start: true,
    });
  });

  it('leaves an already-active running service alone', () => {
    expect(planVersionSwitch({ runtime: 'mysql', active: true, running: true })).toEqual({
      setActive: false,
      restart: false,
      start: false,
    });
  });

  it('starts an already-active service that is not running', () => {
    expect(planVersionSwitch({ runtime: 'mysql', active: true, running: false })).toEqual({
      setActive: false,
      restart: false,
      start: true,
    });
  });
});
