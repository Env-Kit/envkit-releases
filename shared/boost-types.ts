/**
 * - `unavailable`: not a Laravel site or Boost not installed — nothing to offer.
 * - `missing`: Boost present, no envkit.md yet → "Add EnvKit to Boost guidelines".
 * - `outdated`: our marker is older than this build's → "Update EnvKit guideline".
 * - `current`: up to date (or written by a newer EnvKit) → nothing to show.
 * - `foreign`: an envkit.md without our marker — the user's own; never overwritten
 *   unless explicitly asked (`overwrite`).
 */
export type BoostGuidelineState = 'unavailable' | 'missing' | 'outdated' | 'current' | 'foreign';

export interface BoostGuidelineStatus {
  state: BoostGuidelineState;
  boost: boolean;
  /** Absolute path of `.ai/guidelines/envkit.md`. */
  path: string;
  installedVersion: number | null;
  currentVersion: number;
  /**
   * What boost.json says: `missing` = Boost was never installed (boost:update
   * will refuse), `guidelines-off` = boost:update won't regenerate guidelines.
   */
  boostConfig: 'ok' | 'missing' | 'guidelines-off';
}

export interface AddBoostGuidelineResult {
  path: string;
  /** created / updated = file written; unchanged = already current (still regenerated). */
  file: 'created' | 'updated' | 'unchanged';
  version: number;
  /** The `php artisan boost:update` step. The file is kept when it fails. */
  update: { ok: boolean; command: string; output: string };
  boostConfig: BoostGuidelineStatus['boostConfig'];
}
