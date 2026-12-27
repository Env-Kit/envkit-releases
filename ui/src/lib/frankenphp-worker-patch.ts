import { siteRunsPhp } from './site-log-tabs';

export interface WorkerPatch {
  enabled?: boolean;
  file?: string | null;
  num?: number | null;
}

/**
 * Whether Site → Run offers worker mode: the engine takes it only for sites served through PHP
 * (frankenphp_worker::enable_refusal). `isNode` isn't enough to tell: it is false for Laravel
 * (Rust), Laravel (Go) and HydePHP sites, which run behind a server of their own.
 */
export function workerModeOffered(site: { framework: string; isProxy?: boolean }): boolean {
  return !site.isProxy && siteRunsPhp(site.framework);
}

/** The Worker script / Threads inputs as a patch: empty means "use the default". */
export function workerFieldsPatch(file: string, threads: string): Pick<WorkerPatch, 'file' | 'num'> {
  return { file: file.trim() || null, num: threads.trim() ? Number(threads.trim()) : null };
}

/**
 * What the worker-mode toggle saves. Turning it on carries the inputs as they are now:
 * a script typed but not saved yet was dropped, so the site fell back to
 * public/index.php ("worker script is public/worker.php, but on start it still looks
 * for public/index.php"). Turning it off touches nothing else.
 */
export function workerTogglePatch(enabled: boolean, file: string, threads: string): WorkerPatch {
  return enabled ? { enabled, ...workerFieldsPatch(file, threads) } : { enabled };
}
