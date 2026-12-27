/**
 * The top bar's Start all / Stop all button. While the services start at launch it is Stop all
 * and can be pressed: a database may take minutes to come up, and the engine ends the launch
 * start with it (Engine::launch_autostart). Every other top-bar action waits for the launch.
 */
export function runToggle(opts: { bootstrapping: boolean; hasAnyInstalled: boolean; states: readonly string[] }): {
  action: 'start-all' | 'stop-all';
  disabled: boolean;
} {
  const active = opts.bootstrapping || opts.states.some((s) => s === 'running' || s === 'starting');
  return { action: active ? 'stop-all' : 'start-all', disabled: !opts.hasAnyInstalled };
}
