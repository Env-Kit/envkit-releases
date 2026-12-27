import type { PackageManager } from './package-manager-types';

/** Tool a site's scripts run with (Deno sites use `deno task`). */
export type ScriptRunner = PackageManager | 'deno';

/** The Scripts section's view of a site (IPC + MCP payload). */
export interface SiteScriptsInfo {
  hasPackageJson: boolean;
  /** package.json parsed; false = show a "can't read package.json" note. */
  valid: boolean;
  runner: ScriptRunner;
  /** The exact install command the terminal will run. */
  installCommand: string;
  /**
   * The script EnvKit's managed dev server runs (Node sites only). Its Run
   * opens the dev-server terminal, which stops the managed server first.
   */
  devScript: string | null;
  /**
   * `command` is the script body from package.json; `runCommand` is how EnvKit
   * runs it (`pnpm run build`, …), null when the name isn't safe to run.
   */
  scripts: { name: string; command: string; runnable: boolean; runCommand: string | null }[];
}
