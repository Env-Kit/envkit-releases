/**
 * Sites list dev control: which sites get a start/stop control for their dev
 * process, and how its state is reported. Pure (no fs/net), so the engine, the
 * IPC types and the renderer share one definition and it is unit-tested.
 *
 * - Node framework sites run EnvKit's managed dev server (`kind: 'devServer'`).
 * - PHP sites with a `dev` script in package.json (Laravel + Vite and friends)
 *   run it as an in-app script run (`kind: 'script'`), the same run the site's
 *   Scripts page starts, stops and shows the output of.
 */

/** The package.json script a PHP site's dev control runs (`npm run dev`). */
export const SITE_DEV_SCRIPT = 'dev';

export type SiteDevKind = 'devServer' | 'script';

/**
 * - `running`: EnvKit's own process is up (Stop works).
 * - `external`: a Vite dev server started outside EnvKit is answering on the
 *   port in the site's `public/hot` file — up, but not ours to stop.
 * - `failed`: the dev server's supervisor gave up, or the last run exited non-zero.
 * - `stopped`: nothing runs.
 */
export type SiteDevState = 'running' | 'external' | 'failed' | 'stopped';

export interface SiteDevStatus {
  kind: SiteDevKind;
  state: SiteDevState;
  /** Engine message for a failed dev server, or the failed run's exit code. */
  message?: string;
  exitCode?: number | null;
}

/** One site's entry in `envkit.site.devStatus()`; sites without package.json are absent. */
export interface SiteDevInfo {
  /** package.json has at least one script: the Scripts page has something to run. */
  hasScripts: boolean;
  /** The dev control, or null when this site doesn't get one. */
  dev: SiteDevStatus | null;
}

export interface SiteDevKindInput {
  isNode: boolean;
  isProxy: boolean;
  /** `site.enabled !== false`. */
  enabled: boolean;
  /** Effective serve mode (the site's own, else the global default). */
  serveMode: 'dev' | 'prod';
  hasPackageJson: boolean;
  /** package.json has a `dev` script whose name EnvKit can run. */
  hasDevScript: boolean;
}

/** Which dev control a site gets, or null for none. */
export function siteDevKind(input: SiteDevKindInput): SiteDevKind | null {
  if (input.isProxy || !input.enabled || !input.hasPackageJson) return null;
  // A Node site in production mode runs a prod server/static build, not a dev server.
  if (input.isNode) return input.serveMode === 'dev' ? 'devServer' : null;
  return input.hasDevScript ? 'script' : null;
}

/** Dev server (ManagedProcess) state → the list's state. */
export function devServerDevState(state: string | undefined): SiteDevState {
  if (state === 'running') return 'running';
  if (state === 'error') return 'failed';
  return 'stopped';
}

/**
 * `dev` script run + Vite hot file → the list's state. An in-app run that is
 * running wins; otherwise a live external Vite shows as up; otherwise the last
 * run's outcome (non-zero exit = failed; a clean exit or a Stop = stopped).
 */
export function scriptDevState(
  run: { state: 'running' | 'exited' | 'failed' | 'stopped' } | undefined,
  externalViteUp: boolean,
): SiteDevState {
  if (run?.state === 'running') return 'running';
  if (externalViteUp) return 'external';
  if (run?.state === 'failed') return 'failed';
  return 'stopped';
}

/** What the card's start/stop button does for a status. */
export function siteDevAction(status: SiteDevStatus): 'start' | 'stop' | null {
  if (status.state === 'running') return 'stop';
  if (status.state === 'external') return null;
  return 'start';
}
