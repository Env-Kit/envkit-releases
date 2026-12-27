import { memo, useEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react';
import { cn } from '@/lib/utils';
import { usePrefersReducedMotion } from '@/lib/use-prefers-reduced-motion';

/**
 * Small Lottie animations for moments that mean something: a deploy finished, a connection
 * worked, there is nothing here yet. Calm by design (motion carries meaning): one per
 * moment, plays once unless `loop`, and it is never needed to understand the screen.
 *
 * - The player (lottie-web's light SVG build, no `eval`, ~45 KB gzip) and every animation load
 *   lazily in their own chunks, bundled with the app (no CDN; works offline).
 * - Until they arrive, a box of the same size holds the place (or `fallback`), so nothing jumps.
 * - Reduced motion (the OS setting or Settings → Performance → Reduce visual effects) shows the
 *   final frame, still.
 * - A hidden window pauses it; it resumes when shown.
 *
 * Colours that follow the theme are painted from CSS tokens (`.ek-anim .ak-*` in globals.css);
 * the success check keeps the brand mint→teal in both themes. Sources: assets/anim/LICENSES.md.
 */

type AnimData = Record<string, unknown>;
type Loader = () => Promise<{ default: unknown }>;

const ANIMS = {
  success: () => import('@/assets/anim/success.json'),
  failure: () => import('@/assets/anim/failure.json'),
  warning: () => import('@/assets/anim/warning.json'),
  connected: () => import('@/assets/anim/connected.json'),
  empty: () => import('@/assets/anim/empty.json'),
  celebrate: () => import('@/assets/anim/celebrate.json'),
} satisfies Record<string, Loader>;

export type AnimName = keyof typeof ANIMS;

/** Google Noto Animated Emoji (CC BY 4.0), bundled. Keys are the codepoints, `_`-joined. */
const EMOJI = {
  '1f680': () => import('@/assets/anim/emoji/1f680.json'), // 🚀
  '1f389': () => import('@/assets/anim/emoji/1f389.json'), // 🎉
  '2705': () => import('@/assets/anim/emoji/2705.json'), // ✅
  '26a0_fe0f': () => import('@/assets/anim/emoji/26a0_fe0f.json'), // ⚠️
  '1f44b': () => import('@/assets/anim/emoji/1f44b.json'), // 👋
  '2728': () => import('@/assets/anim/emoji/2728.json'), // ✨
  '1f525': () => import('@/assets/anim/emoji/1f525.json'), // 🔥
  '1f50c': () => import('@/assets/anim/emoji/1f50c.json'), // 🔌
  '1f4e6': () => import('@/assets/anim/emoji/1f4e6.json'), // 📦
} satisfies Record<string, Loader>;

export type EmojiCode = keyof typeof EMOJI;

export function isAnimName(name: string): name is AnimName {
  return Object.prototype.hasOwnProperty.call(ANIMS, name);
}

export function isAnimatedEmoji(code: string): code is EmojiCode {
  return Object.prototype.hasOwnProperty.call(EMOJI, code);
}

/** "26a0_fe0f" → "⚠️". Null for anything that isn't a codepoint list. */
export function emojiGlyph(code: string): string | null {
  const parts = code.toLowerCase().split(/[_-]/);
  if (parts.length === 0 || !parts.every((p) => /^[0-9a-f]{2,6}$/.test(p))) return null;
  const cps = parts.map((p) => parseInt(p, 16));
  if (cps.some((cp) => cp > 0x10ffff)) return null;
  return String.fromCodePoint(...cps);
}

// ── player ────────────────────────────────────────────────────────────────────

/** The part of lottie-web's AnimationItem the playback rules use (fakeable in tests). */
export interface LottieLike {
  play(): void;
  pause(): void;
  goToAndStop(value: number, isFrame?: boolean): void;
  totalFrames: number;
}

export type Playback = 'static' | 'paused' | 'playing' | 'done';

/**
 * Apply the playback rules to a loaded animation:
 * still (reduced motion) → its final frame; a play-once that finished → leave it on
 * its last frame; hidden window → paused; otherwise playing.
 */
export function syncPlayback(
  a: LottieLike,
  s: { still: boolean; hidden: boolean; done: boolean },
): Playback {
  if (s.still) {
    a.goToAndStop(Math.max(0, a.totalFrames - 1), true);
    return 'static';
  }
  if (s.done) return 'done';
  if (s.hidden) {
    a.pause();
    return 'paused';
  }
  a.play();
  return 'playing';
}

type LottieModule = typeof import('lottie-web/build/player/lottie_light');
let playerPromise: Promise<LottieModule['default']> | null = null;
function loadPlayer(): Promise<LottieModule['default']> {
  playerPromise ??= import('lottie-web/build/player/lottie_light').then((m) => m.default);
  // A failed chunk load (rare: an app update swapped the files) may be retried next mount.
  playerPromise.catch(() => {
    playerPromise = null;
  });
  return playerPromise;
}

interface PlayerProps {
  load: Loader;
  size: number;
  loop: boolean;
  still: boolean;
  fallback?: ReactNode;
  label?: string;
  className?: string;
  style?: CSSProperties;
  onComplete?: () => void;
}

function Player({ load, size, loop, still, fallback, label, className, style, onComplete }: PlayerProps) {
  const host = useRef<HTMLDivElement>(null);
  const item = useRef<(LottieLike & { destroy(): void }) | null>(null);
  const done = useRef(false);
  const onCompleteRef = useRef(onComplete);
  onCompleteRef.current = onComplete;
  const [ready, setReady] = useState(false);
  const stillRef = useRef(still);
  stillRef.current = still;

  // Load the player + the data, build the animation once per source.
  useEffect(() => {
    let live = true;
    done.current = false;
    setReady(false);
    Promise.all([loadPlayer(), load()])
      .then(([lottie, mod]) => {
        if (!live || !host.current) return;
        // lottie-web completes the data object in place: give it its own copy.
        const animationData = JSON.parse(JSON.stringify(mod.default)) as AnimData;
        const a = lottie.loadAnimation({
          container: host.current,
          renderer: 'svg',
          loop,
          autoplay: false,
          animationData,
          rendererSettings: { preserveAspectRatio: 'xMidYMid meet' },
        });
        a.addEventListener('complete', () => {
          done.current = true;
          onCompleteRef.current?.();
        });
        item.current = a;
        syncPlayback(a, { still: stillRef.current, hidden: document.hidden, done: false });
        setReady(true);
      })
      .catch(() => {
        // No animation is fine: the placeholder/fallback stays.
      });
    return () => {
      live = false;
      item.current?.destroy();
      item.current = null;
    };
    // The source and loop mode define the animation; size/still are applied without a rebuild.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [load, loop]);

  // Reduced motion switched while shown.
  useEffect(() => {
    const a = item.current;
    if (a) syncPlayback(a, { still, hidden: document.hidden, done: done.current });
  }, [still, ready]);

  // Never animate in a hidden window.
  useEffect(() => {
    const onVis = () => {
      const a = item.current;
      if (a) syncPlayback(a, { still: stillRef.current, hidden: document.hidden, done: done.current });
    };
    document.addEventListener('visibilitychange', onVis);
    return () => document.removeEventListener('visibilitychange', onVis);
  }, []);

  return (
    <span
      className={cn('ek-anim relative inline-block shrink-0 align-middle', className)}
      style={{ width: size, height: size, ...style }}
      role={label ? 'img' : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
    >
      {!ready && fallback != null && <span className="absolute inset-0 flex items-center justify-center">{fallback}</span>}
      <span ref={host} className="absolute inset-0 block" />
    </span>
  );
}

// ── public components ─────────────────────────────────────────────────────────

export interface AnimProps {
  name: AnimName;
  /** Width and height in px (default 48). */
  size?: number;
  /** Loop; default plays once and rests on the last frame. */
  loop?: boolean;
  /** Always show the still frame. Reduced motion does this on its own. */
  still?: boolean;
  /** Shown until the animation is ready (e.g. the plain icon). Default: an empty box of the same size. */
  fallback?: ReactNode;
  /** An accessible name; without it the animation is decorative (aria-hidden). */
  label?: string;
  className?: string;
  style?: CSSProperties;
  onComplete?: () => void;
}

/** `<Anim name="success" size={64} />`. An unknown name renders nothing. */
export const Anim = memo(function Anim({ name, size = 48, loop = false, still = false, ...rest }: AnimProps) {
  const reduced = usePrefersReducedMotion();
  if (!isAnimName(name)) return null;
  return <Player load={ANIMS[name]} size={size} loop={loop} still={still || reduced} {...rest} />;
});

export interface EmojiProps {
  /** Codepoints, `_`-joined, as Noto names them: "1f680", "26a0_fe0f". */
  code: string;
  /** Play the Noto animation (bundled set only); otherwise, or with reduced motion, the glyph. */
  animated?: boolean;
  size?: number;
  loop?: boolean;
  label?: string;
  className?: string;
}

/** An emoji: animated (Noto Animated Emoji, CC BY 4.0) when asked and available, the plain glyph otherwise. */
export const Emoji = memo(function Emoji({ code, animated = false, size = 24, loop = false, label, className }: EmojiProps) {
  const reduced = usePrefersReducedMotion();
  const glyph = emojiGlyph(code);
  const plain = (
    <span
      className={cn('inline-block shrink-0 text-center align-middle leading-none', className)}
      style={{ width: size, height: size, fontSize: Math.round(size * 0.86) }}
      role={label ? 'img' : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
    >
      {glyph}
    </span>
  );
  if (!glyph) return null;
  if (!animated || reduced || !isAnimatedEmoji(code)) return plain;
  return (
    <Player
      load={EMOJI[code]}
      size={size}
      loop={loop}
      still={false}
      label={label}
      className={className}
      fallback={<span style={{ fontSize: Math.round(size * 0.86), lineHeight: 1 }}>{glyph}</span>}
    />
  );
});
