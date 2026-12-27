import { useEffect, useRef } from 'react';
import { useAction } from '@/lib/action';
import { useStore } from '@/lib/store';

declare global {
  interface Window {
    /** Asked by main before it unloads the hidden window (main/window-unload.ts). */
    __envkitCanUnload?: () => boolean;
  }
}

/**
 * The main window is destroyed after a long close-to-tray to free its renderer.
 * Only main can see that it's hidden; only the renderer knows whether anything
 * would be lost — an action or install still running, or an open dialog that
 * may hold typed input. Main calls this right before unloading.
 */
export function useUnloadGuard(): void {
  const { anyBusy } = useAction();
  const { installProgress } = useStore();
  const busy = useRef(false);
  busy.current = anyBusy || Object.keys(installProgress).length > 0;
  useEffect(() => {
    window.__envkitCanUnload = () =>
      !busy.current && !document.querySelector('[role="dialog"], [role="alertdialog"], [aria-modal="true"]');
    return () => {
      delete window.__envkitCanUnload;
    };
  }, []);
}
