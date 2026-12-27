/**
 * package.json scripts run inside the app (Scripts section → Run): one child
 * per (site, script), stdout + stderr captured into a capped buffer the UI
 * polls, Stop kills the whole tree. Unlike site processes these are not
 * supervised — a build that exits is done, not crashed. So
 * dev/watch/build run without a terminal window, with the log in EnvKit.
 */

export type ScriptRunState = 'running' | 'exited' | 'failed' | 'stopped';

export interface ScriptRunInfo {
  site: string;
  script: string;
  command: string;
  state: ScriptRunState;
  exitCode: number | null;
  startedAt: number;
  endedAt: number | null;
}
