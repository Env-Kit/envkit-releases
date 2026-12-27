import { useEffect, useState } from 'react';
import { envkit } from './envkit';

/**
 * macOS vibrant window (see src/main/window-material.ts). Main decides whether
 * the window is vibrant; the renderer only mirrors it as `html.vibrancy`, which
 * globals.css keys on to make #root transparent and paint the chrome/pane with
 * alpha fills so the OS blur shows through. Never true off macOS.
 */
export const VIBRANCY_CLASS = 'vibrancy';

export function applyVibrancyClass(on: boolean): void {
  document.documentElement.classList.toggle(VIBRANCY_CLASS, on);
}

/** Ask main for the current state and apply it (called before first paint). */
export async function syncVibrancyClass(): Promise<void> {
  try {
    applyVibrancyClass((await envkit.window.getVibrancy?.()) === true);
  } catch {
    applyVibrancyClass(false);
  }
}

/** Live vibrancy state; keeps `html.vibrancy` in step with main's pushes. */
export function useVibrancy(): boolean {
  const [on, setOn] = useState(() =>
    document.documentElement.classList.contains(VIBRANCY_CLASS),
  );
  useEffect(() => {
    return envkit.window.onVibrancy?.((next) => {
      applyVibrancyClass(next);
      setOn(next);
    });
  }, []);
  return on;
}
