import type { RendererErrorReport } from '@shared/ipc';

/**
 * Renderer-side crash capture. The renderer runs in its own Chromium process,
 * so its errors never reach the main-process app.log on their own — these hooks
 * forward them over IPC so every failure (thrown errors, rejected promises,
 * console.error, React render crashes) lands in one log file.
 *
 * Everything here is defensive: reporting must never itself throw or recurse.
 */

let reportingInProgress = false;

/** Forward a single error report to the main process (best-effort, never throws). */
export function reportError(report: RendererErrorReport): void {
  if (reportingInProgress) return; // guard against console.error recursion
  reportingInProgress = true;
  try {
    window.envkit?.diagnostics?.report({
      ...report,
      url: report.url ?? window.location.hash ?? window.location.href,
    });
  } catch {
    // swallow — the app must keep running even if the bridge is unavailable
  } finally {
    reportingInProgress = false;
  }
}

/**
 * A dynamic import failing mid-session means the on-disk renderer assets were
 * replaced under us (an update installed while the app was open) — the old
 * hashed chunk files are gone, so lazy routes crash until a full reload picks
 * up the new index. Reload once instead of stranding the user on a dead page.
 */
const STALE_CHUNK_RE = /Failed to fetch dynamically imported module|Importing a module script failed/i;

function reloadOnceForStaleChunk(message: string): boolean {
  if (!STALE_CHUNK_RE.test(message)) return false;
  const KEY = 'envkit.staleChunkReloaded';
  if (sessionStorage.getItem(KEY)) return false; // avoid a reload loop
  try {
    sessionStorage.setItem(KEY, '1');
  } catch {
    return false;
  }
  reloadWindow();
  return true;
}

let installed = false;

/** Install global handlers for uncaught errors, rejected promises, console.error. */
export function installGlobalErrorReporting(): void {
  if (installed) return;
  installed = true;

  window.addEventListener('error', (event) => {
    const err = event.error;
    reportError({
      source: 'window.onerror',
      message: err?.message ?? event.message ?? 'Unknown error',
      stack: err?.stack,
    });
  });

  window.addEventListener('unhandledrejection', (event) => {
    const reason = event.reason;
    const isErr = reason instanceof Error;
    const message = isErr ? reason.message : String(reason);
    // Stale chunk after an in-place update: recover with one reload and skip
    // the webhook report (expected condition, not a crash to page anyone on).
    if (reloadOnceForStaleChunk(message)) return;
    reportError({
      source: 'unhandledrejection',
      message,
      stack: isErr ? reason.stack : undefined,
    });
  });

  // Tee console.error to the log file without losing the devtools output.
  const origError = console.error.bind(console);
  console.error = (...args: unknown[]) => {
    const message = args
      .map((a) => {
        if (a instanceof Error) return a.stack ?? `${a.name}: ${a.message}`;
        if (typeof a === 'string') return a;
        try {
          return JSON.stringify(a);
        } catch {
          return String(a);
        }
      })
      .join(' ');
    reportError({ source: 'console.error', message });
    origError(...args);
  };
}

/**
 * Reload the window. Main does it: a renderer `location.reload()` counts as a
 * navigation and main's will-navigate lock blocks it (index.ts).
 */
export function reloadWindow(): void {
  const reload = window.envkit?.window?.reload;
  if (reload) reload();
  else window.location.reload();
}
