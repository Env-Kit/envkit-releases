import { describe, expect, it } from 'vitest';
import { runToggle } from '../run-toggle';

describe('the top bar Start all / Stop all button', () => {
  const installed = { bootstrapping: false, hasAnyInstalled: true };

  it('is Stop all, and usable, while the services start at launch', () => {
    expect(runToggle({ bootstrapping: true, hasAnyInstalled: true, states: ['stopped', 'stopped'] })).toEqual({ action: 'stop-all', disabled: false });
    expect(runToggle({ bootstrapping: true, hasAnyInstalled: true, states: ['starting', 'stopped'] })).toEqual({ action: 'stop-all', disabled: false });
  });

  it('is Stop all while a service runs or is still starting', () => {
    expect(runToggle({ ...installed, states: ['stopped', 'running'] }).action).toBe('stop-all');
    expect(runToggle({ ...installed, states: ['starting'] }).action).toBe('stop-all');
  });

  it('goes back to Start all once everything is stopped and the launch is over', () => {
    expect(runToggle({ ...installed, states: ['stopped', 'failed', 'not_configured'] })).toEqual({ action: 'start-all', disabled: false });
  });

  it('has nothing to do without an installed service', () => {
    expect(runToggle({ bootstrapping: true, hasAnyInstalled: false, states: [] }).disabled).toBe(true);
    expect(runToggle({ bootstrapping: false, hasAnyInstalled: false, states: [] }).disabled).toBe(true);
  });
});
