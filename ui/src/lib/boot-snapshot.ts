/**
 * A main window the Tauri shell rebuilt after unloading it while hidden in the tray
 * (desktop/src/unload.rs) starts from the page's last status and config: the old page
 * handed them over when it agreed to unload (`__envkitUnloadSnapshot`, set by the store),
 * and the shell sets them as `window.__envkitBoot` before the app's scripts run. The store
 * renders with them on the first render (no boot splash, no wait for the first poll) and
 * refreshes as usual; the reopen also skips the page entrance and preloads the route's
 * chunk (main.tsx), so nothing animates or suspends while the window appears.
 * Electron never sets it: there the window boots as before.
 */
export interface BootSnapshot {
  status?: unknown;
  config?: unknown;
}

declare global {
  interface Window {
    __envkitBoot?: BootSnapshot;
    /** Asked by the Tauri shell right before it unloads the hidden window. */
    __envkitUnloadSnapshot?: () => BootSnapshot;
  }
}

let snapshot: BootSnapshot | null | undefined;

/** The snapshot this page was rebuilt with (read once; null for a normal launch). */
export function bootSnapshot(): BootSnapshot | null {
  if (snapshot === undefined) {
    try {
      const s = window.__envkitBoot;
      snapshot = s && typeof s === 'object' ? s : null;
      delete window.__envkitBoot;
    } catch {
      snapshot = null;
    }
  }
  return snapshot;
}

/** This page is a reopen after an unload. */
export function isReopen(): boolean {
  return bootSnapshot() !== null;
}
