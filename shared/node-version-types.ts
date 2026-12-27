export interface ResolvedNode {
  dir: string | null;
  version: string | null;
  source: 'nvmrc' | 'bundled' | 'global' | null;
  /** Who installed the Node that runs: nvm, EnvKit (Services → Node.js), or a node found on PATH. */
  from: 'nvm' | 'envkit' | 'path' | null;
  /**
   * The `.nvmrc` / `.node-version` spec the project asks for (null without a pin,
   * or when resolving with ignorePin). Set while `source` is not 'nvmrc' means
   * no installed Node matches it and `dir` is a fallback.
   */
  pin: string | null;
}

/** What Site detail's Node picker needs about one site. */
export interface SiteNodeInfo {
  /** The pinned spec (`.nvmrc` first, else `.node-version`), or null. */
  nvmrc: string | null;
  /** Which file the pin comes from. */
  pinFile: '.nvmrc' | '.node-version' | null;
  /** True when "Default" may clear the pin (no pin, or a `.nvmrc` EnvKit wrote, unchanged, not tracked by Git). */
  pinRemovable: boolean;
  /** Why "Default" is not offered: the pin file is committed, not EnvKit's, or a `.node-version`. */
  pinLock: 'tracked' | 'not-ours' | 'node-version' | null;
  /** The Node the site runs on now. */
  resolved: ResolvedNode;
  /** The Node it would run on without a pin ("Default"). */
  defaultResolved: ResolvedNode;
  /** Versions installed with nvm (nvm-windows, or nvm-sh's ~/.nvm on macOS/Linux; empty without nvm). */
  nvmVersions: string[];
  /** Versions EnvKit installed (Services → Node.js). */
  envkitVersions: string[];
}
