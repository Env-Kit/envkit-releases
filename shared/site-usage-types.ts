/**
 * Site usage types (Site Sleep). Type-only, so the renderer and shared/ipc.ts
 * can reference them without pulling in engine/site-usage.ts (which runs `ps`).
 */

export interface UsageGroup {
  kind: 'horizon' | 'queue' | 'scheduler' | 'reverb' | 'octane' | 'dev' | 'custom';
  label: string;
  processes: number;
  rssBytes: number;
  cpuPercent: number;
}

export interface SiteUsage {
  /** Memory in bytes: physical footprint on macOS (incl. compressed pages), RSS / working set elsewhere. */
  rssBytes: number;
  cpuPercent: number;
  groups: UsageGroup[];
}

/**
 * One site's row in `envkit.site.usage()`: live usage plus when it was last
 * opened (ISO, or null). `running` counts the site's managed background
 * processes that have a pid, independent of the OS listing: when the listing
 * fails (e.g. PowerShell blocked on Windows) memory reads 0 but `running` still
 * tells "nothing runs" apart from "running, not measured".
 */
export type SiteUsageReport = SiteUsage & { lastVisit: string | null; running: number };
