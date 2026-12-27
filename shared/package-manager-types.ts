/** Node package managers EnvKit can drive for a site's dev server + installs. */
export type PackageManager = 'npm' | 'pnpm' | 'yarn' | 'bun';

export type ManagedPm = 'pnpm' | 'yarn';

export type PmId = 'npm' | ManagedPm | 'bun';

export interface PmToolStatus {
  id: PmId;
  /** Found for the active Node (or on PATH, for a standalone pnpm/yarn/bun). */
  available: boolean;
  /** '' when unknown. */
  version: string;
  /**
   * - `node`: ships with the Node runtime (npm);
   * - `global`: installed with `npm i -g` into this Node's global prefix;
   * - `standalone`: a separate install found on PATH or its default home;
   * - `runtime`: the Bun runtime (Services → Bun or PATH).
   */
  source: 'node' | 'global' | 'standalone' | 'runtime' | null;
  path: string;
}

export interface PackageManagersStatus {
  /** Bin dir of the active Node; null when no Node is installed. */
  nodeDir: string | null;
  nodeVersion: string | null;
  /** npm's global prefix (where `npm i -g` installs). */
  globalPrefix: string | null;
  corepack: boolean;
  tools: PmToolStatus[];
  /** Where the global pnpm/yarn commands are and whether a terminal finds them; null when neither is installed with npm. */
  pmPath: PmPathState | null;
}

export interface PmPathState {
  /** Folder holding the `pnpm` / `yarn` commands `npm i -g` wrote. */
  dir: string;
  /** That folder is one of EnvKit's PATH entries (Tools → Environment Path). */
  onPath: boolean;
  /** It is the active Node's own folder, so putting Node.js on PATH puts them there too. */
  addable: boolean;
}
