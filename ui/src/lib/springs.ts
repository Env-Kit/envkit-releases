import type { Transition } from 'motion/react';

/**
 * Rune's motion tokens (github.com/anomalyco/rune, crates/rune-motion/src/tokens.rs, MIT) for
 * motion/react. Rune is a native renderer, so its components can't run in the webview; its springs
 * can: `Spring::new(duration, bounce)` is ω = 2π / duration, stiffness ω², damping 2(1 − bounce)ω
 * at mass 1.
 */
export function spring(duration: number, bounce = 0) {
  const omega = (2 * Math.PI) / duration;
  return { type: 'spring', mass: 1, stiffness: omega * omega, damping: 2 * (1 - bounce) * omega } as const satisfies Transition;
}

/** Small controls answering a click. */
export const SNAP = spring(0.25);
/** The default state change. */
export const SETTLE = spring(0.3);
/** Siblings sliding into a gap. */
export const REFLOW = spring(0.4);
/** Pages travelling. */
export const GLIDE = spring(0.32);
/** Presses and confirmations: a little life. */
export const POP = spring(0.25, 0.15);
/** Slow reveals the eye should follow. */
export const DRIFT = spring(0.85);
