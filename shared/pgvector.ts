/** pgvector status shared by the engine (src/bundled/pgvector.ts) and the renderer. */
export type PgvectorUnavailableReason = 'not-installed' | 'unknown-layout' | 'no-artifact';

export interface PgvectorStatus {
  pgVersion: string;
  pgMajor: string;
  /** Installed pgvector version, or null. */
  installedVersion: string | null;
  /** Version EnvKit would install (null when no artifact exists). */
  availableVersion: string | null;
  /** Majors that do have an artifact on this platform (for the "unavailable" message). */
  supportedMajors: string[];
  unavailableReason: PgvectorUnavailableReason | null;
  /**
   * Linux (new EnvKit): the distribution package Install adds, since EnvKit runs the distro's
   * PostgreSQL there; null/absent elsewhere or when no supported package manager was found.
   */
  package?: string | null;
  /**
   * Linux, an install answer only: the distribution has no package for this major, and the
   * PostgreSQL project's repository (this name) can be added. Nothing changed yet; ask the
   * user, then install again with `addRepository`.
   */
  needsRepository?: string | null;
}

/** True when `candidate` is a newer dotted version than `current` ("0.8.7" > "0.8.6"). */
export function isNewerPgvectorVersion(candidate: string, current: string): boolean {
  const a = candidate.split('.').map(Number);
  const b = current.split('.').map(Number);
  if ([...a, ...b].some((n) => !Number.isFinite(n))) return false;
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    const d = (a[i] ?? 0) - (b[i] ?? 0);
    if (d !== 0) return d > 0;
  }
  return false;
}
