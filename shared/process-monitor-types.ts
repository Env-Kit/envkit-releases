import type { UsageGroup } from './site-usage-types';

/**
 * Monitor page types. Type-only, so the renderer and shared/ipc.ts can use them
 * without pulling in engine/process-monitor.ts (which lists OS processes).
 */

/**
 * What a group of processes is: one service (nginx, PHP 8.3, MariaDB 11.4, …),
 * one site (its dev server, queue workers, Octane, …), EnvKit's own app
 * processes, or `other`: processes EnvKit started that belong to none of those
 * (a running cron job, a share tunnel, a helper).
 */
export type MonitorGroupKind = 'service' | 'site' | 'app' | 'other';

/**
 * What part of its site a process runs: Site Sleep's kinds, a package.json script started from
 * EnvKit (`script`), or the site's PHP when no other site uses that version (`php`).
 */
export type MonitorPartKind = UsageGroup['kind'] | 'script' | 'php';

/**
 * A site process's role uses Site Sleep's kinds (the UI already names them);
 * an app process carries Electron's process type ("Browser", "Tab", "GPU",
 * "Utility") with its service name as `label` when it has one.
 */
export type MonitorRole =
  | { kind: MonitorPartKind; label: string }
  | { kind: 'app'; type: string; label: string };

/**
 * Whether "End process" may touch a process, or why not: `app` (EnvKit itself), `database`,
 * `managed` (it has its own Stop, EnvKit would start it again), `system`, `unknown` (no start
 * time to tell it apart by).
 */
export type MonitorEnd = 'ok' | 'app' | 'database' | 'managed' | 'system' | 'unknown';

/** Fields marked "newer engine" are missing from an older engine's answer. */
export interface MonitorProcess {
  pid: number;
  /** Its parent's pid (newer engine). */
  ppid?: number;
  /** Executable name ("php-cgi.exe", "nginx"); empty when the listing gave none. */
  name: string;
  /** What the process does inside its group (a site's queue worker, the app's GPU process, …). */
  role?: MonitorRole;
  /** Memory in bytes, see {@link ProcessMonitorReport.memoryMetric}. */
  rssBytes: number;
  /** Per-core percent over the last few seconds (one busy core = 100). */
  cpuPercent: number;
  /**
   * The part of its site it belongs to (newer engine): `dev`, `scheduler`, `reverb`, `octane`,
   * `worker:<id>`, `process:<id>`, `script:<name>`, `php:<service>`. The whole tree of a part's
   * process carries it.
   */
  part?: string;
  /** The worker's or process's id, the script's name, the PHP service's id. */
  partId?: string;
  /** What the dev server's slot really runs: the app itself (`rust`, `go`) or its build (`prod`). */
  variant?: 'rust' | 'go' | 'prod';
  /** Its start time, opaque (newer engine): sent back with `endProcess` so a reused pid is never hit. */
  started?: string;
  end?: MonitorEnd;
}

export interface MonitorGroup {
  /** Stable key: `service:<status name>`, `site:<site name>`, `app`, `other`. */
  id: string;
  kind: MonitorGroupKind;
  /** Display name: a product name ("PHP 8.3.14"), a site name, or empty for app/other (the UI names those). */
  label: string;
  rssBytes: number;
  cpuPercent: number;
  /** Heaviest first. */
  processes: MonitorProcess[];
  /** A service that keeps data. */
  database?: boolean;
  /** The active web server. */
  web?: boolean;
  /** A PHP version no site uses (certain). */
  unused?: boolean;
  /** Runs for another service, without a page or a Stop of its own. */
  helper?: boolean;
  /** A site's last visit (ISO), when its access log tells. */
  lastVisit?: string;
}

/** `ended: false` leaves the process alone and says why. */
export type EndProcessResult =
  | { ended: true; pids: number[] }
  | { ended: false; reason: Exclude<MonitorEnd, 'ok'> | 'gone' | 'changed' };

/** The sites a service serves. `known` false: there may be others. */
export interface ServiceUsedBy {
  known: boolean;
  sites: string[];
}

export interface ProcessMonitorReport {
  /** False when the OS process listing failed: every number is then unknown, not zero. */
  measured: boolean;
  /** False on the first reading (no earlier sample to measure CPU against): CPU reads 0 but means "not yet". */
  cpuReady: boolean;
  /** footprint = macOS physical footprint (Activity Monitor); workingSet = Windows; rss = elsewhere. */
  memoryMetric: 'footprint' | 'workingSet' | 'rss';
  rssBytes: number;
  cpuPercent: number;
  processCount: number;
  /** Heaviest first. */
  groups: MonitorGroup[];
  /** The whole computer's memory, when it could be read. */
  computer?: { totalBytes: number; availableBytes: number };
  /** ISO time of the reading. */
  sampledAt: string;
}
