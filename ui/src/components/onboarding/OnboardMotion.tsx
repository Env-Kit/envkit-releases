import { AnimatePresence, motion, type Variants } from 'motion/react';
import { useLayoutEffect, useRef, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { NodeTile } from '@/components/dashboard/NodeTile';
import { useTooltip } from '@/components/ui/Tooltip';
import { StatusDot } from '@/components/ui/primitives';
import { DRIFT, GLIDE, POP, REFLOW, SETTLE, SNAP, spring } from '@/lib/springs';
import { usePrefersReducedMotion } from '@/lib/use-prefers-reduced-motion';
import { cn } from '@/lib/utils';
import { ToolLogo } from './OnboardParts';

/** First-run wizard motion. Only transform and opacity move; MotionConfig stills it for reduced motion. */

const PAGE: Variants = {
  hidden: (dir: number) => ({ opacity: 0, x: dir * 32 }),
  show: { opacity: 1, x: 0, transition: { ...GLIDE, delayChildren: 0.04, staggerChildren: 0.035 } },
};

/** A thing that rises into place after its page; use it inside `OnboardPage`. */
export const RISE: Variants = {
  // No scale: WebKit keeps a layer drawn at its first size, which left card borders soft.
  hidden: { opacity: 0, y: 14 },
  show: { opacity: 1, y: 0, transition: REFLOW },
};

/**
 * Centring puts a page on a fraction of a pixel, and on a 1x display its 1px borders then blur
 * over two. Nudges it onto the grid whenever the page or the window changes size.
 */
function useWholePixels() {
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    const box = el?.parentElement;
    if (!el || !box) return;
    const snap = () => {
      el.style.top = '0px';
      const dpr = window.devicePixelRatio || 1;
      const offGrid = (v: number) => Math.round(v * dpr) / dpr - v;
      const rect = el.getBoundingClientRect();
      el.style.top = `${offGrid(rect.top + box.scrollTop)}px`;
      // From the box, not `rect.left`: the page may still be sliding in.
      el.style.left = `${offGrid(box.getBoundingClientRect().left + (box.clientWidth - rect.width) / 2)}px`;
    };
    snap();
    const observer = new ResizeObserver(snap);
    observer.observe(el);
    observer.observe(box);
    return () => observer.disconnect();
  }, []);
  return ref;
}

/** One wizard page: slides in from the side it is on (`dir` 1 = forward, -1 = back). */
export function OnboardPage({ dir, className, children }: { dir: number; className?: string; children: ReactNode }) {
  const { i18n } = useTranslation();
  const side = i18n.dir() === 'rtl' ? -dir : dir;
  const ref = useWholePixels();
  return (
    <motion.div ref={ref} custom={side} variants={PAGE} initial="hidden" animate="show" className={cn('relative', className)}>
      {children}
    </motion.div>
  );
}

/** A block of a page that rises in turn. */
export function Rise({ className, children }: { className?: string; children: ReactNode }) {
  return (
    <motion.div variants={RISE} className={className}>
      {children}
    </motion.div>
  );
}

/** A check that draws itself. */
export function DrawnCheck({ size = 14, delay = 0 }: { size?: number; delay?: number }) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} fill="none" stroke="currentColor" strokeWidth={3} strokeLinecap="round" strokeLinejoin="round" aria-hidden>
      <motion.path d="M5 12.5l4.5 4.5L19 7.5" initial={{ pathLength: 0, opacity: 0 }} animate={{ pathLength: 1, opacity: 1 }} transition={{ ...REFLOW, delay, opacity: { duration: 0.01, delay } }} />
    </svg>
  );
}

/**
 * Pads its child to a whole, even number of pixels. A button is as wide as its
 * label, a fraction of a pixel in any language, which would push the bordered
 * tiles in or beside it off the pixel grid (blurred on a 1x monitor).
 */
export function WholeWidth({ children }: { children: ReactNode }) {
  const ref = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    const child = el?.firstElementChild;
    if (!el || !child) return;
    const snap = () => {
      const { width } = child.getBoundingClientRect();
      el.style.paddingInlineEnd = `${Math.ceil(width / 2) * 2 - width}px`;
    };
    snap();
    const watch = new ResizeObserver(snap);
    watch.observe(child);
    return () => watch.disconnect();
  }, []);
  return (
    <span ref={ref} className="inline-flex shrink-0">
      {children}
    </span>
  );
}

function StackTile({ id, label }: { id: string; label: string }) {
  const { triggerProps, tooltip } = useTooltip(label);
  return (
    <>
      <span role="img" aria-label={label} className="block" {...triggerProps}>
        <NodeTile id={id} size={28} glow={false}>
          <ToolLogo id={id} size={16} />
        </NodeTile>
      </span>
      {tooltip}
    </>
  );
}

/** What the picked goals will install, as logos that join and leave; hover one for its name. */
export function ToolStack({ tools }: { tools: readonly { id: string; label: string }[] }) {
  return (
    <span className="flex flex-wrap items-center justify-end gap-1.5">
      <AnimatePresence mode="popLayout" initial={false}>
        {tools.map((tool) => (
          <motion.span
            key={tool.id}
            layout
            initial={{ opacity: 0, scale: 0.4, y: 8 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.4, transition: SNAP }}
            transition={{ ...POP, layout: REFLOW }}
          >
            <StackTile {...tool} />
          </motion.span>
        ))}
      </AnimatePresence>
    </span>
  );
}

export type SceneState = 'idle' | 'working' | 'done';

function Wire({ state, delay }: { state: SceneState; delay: number }) {
  const { i18n } = useTranslation();
  const sign = i18n.dir() === 'rtl' ? -1 : 1;
  return (
    <span className="relative h-0.5 w-9 shrink-0 overflow-hidden rounded-full bg-border">
      <motion.span
        className="absolute inset-0 origin-left rounded-full bg-primary/70 rtl:origin-right"
        initial={{ scaleX: 0 }}
        animate={{ scaleX: state === 'working' ? 0 : 1 }}
        transition={{ ...DRIFT, delay }}
      />
      {state === 'working' && (
        <motion.span
          className="absolute inset-y-0 start-0 w-4 rounded-full bg-primary"
          initial={{ x: -16 * sign }}
          animate={{ x: 36 * sign }}
          transition={{ duration: 0.9, ease: 'easeInOut', repeat: Infinity, delay }}
        />
      )}
    </span>
  );
}

/**
 * The wizard's one picture: a project folder, the tools it needs, the site they open. It plays
 * once on the first screen, runs while a site is made, and lands on the success screen.
 */
export function ProjectScene({ state, tools, host }: { state: SceneState; tools: readonly string[]; host?: string }) {
  // Without motion the loops would stop on an empty frame: show the finished picture, breathing.
  const still = usePrefersReducedMotion();
  const busy = state === 'working';
  const working = busy && !still;
  const wire = busy && still ? 'idle' : state;
  const done = state === 'done';
  const shown = tools.slice(0, 4);
  return (
    <div className="flex items-center gap-2.5" aria-hidden>
      <motion.span initial={{ opacity: 0, scale: 0.6 }} animate={{ opacity: 1, scale: 1 }} transition={{ ...POP, delay: 0.08 }}>
        <NodeTile size={52}>
          <Icon name="folder" size={26} />
        </NodeTile>
      </motion.span>
      <Wire state={wire} delay={0.18} />
      <span className={cn('grid gap-1.5', shown.length > 1 && 'grid-cols-2')}>
        {shown.map((id, i) => (
          <motion.span key={id} initial={{ opacity: 0, scale: 0.3 }} animate={{ opacity: 1, scale: 1 }} transition={{ ...POP, delay: 0.3 + i * 0.07 }}>
            <motion.span
              className="block"
              animate={working ? { y: [0, -4, 0] } : { y: 0 }}
              transition={working ? { duration: 1.2, ease: 'easeInOut', repeat: Infinity, delay: i * 0.15 } : SETTLE}
            >
              <NodeTile id={id} size={32} glow={false}>
                <ToolLogo id={id} size={17} />
              </NodeTile>
            </motion.span>
          </motion.span>
        ))}
      </span>
      <Wire state={wire} delay={0.55} />
      <motion.span
        initial={{ opacity: 0, y: 12, scale: 0.92 }}
        animate={{ opacity: 1, y: 0, scale: 1 }}
        transition={{ ...REFLOW, delay: 0.62 }}
        className={cn(
          'relative flex h-[84px] w-44 shrink-0 flex-col overflow-hidden rounded-xl border bg-surface transition-colors duration-300',
          done ? 'border-primary/60' : 'border-border',
        )}
      >
        <span className="flex items-center gap-1 border-b border-border bg-surface-raised/60 px-2 py-1.5">
          <span className="size-1.5 shrink-0 rounded-full bg-text-muted/40" />
          <span className="size-1.5 shrink-0 rounded-full bg-text-muted/40" />
          <span dir="ltr" className="ms-1 min-w-0 flex-1 truncate rounded bg-background/70 px-1.5 py-0.5 text-center font-mono text-2xs leading-tight text-text-secondary">
            {host ?? 'my-app.test'}
          </span>
        </span>
        <span className="relative flex flex-1 flex-col justify-center gap-1.5 px-2.5">
          {done ? (
            <motion.span
              className="mx-auto flex size-8 items-center justify-center rounded-full bg-primary text-primary-foreground"
              initial={{ scale: 0 }}
              animate={{ scale: 1 }}
              transition={{ ...POP, delay: 0.85 }}
            >
              <DrawnCheck size={18} delay={0.95} />
            </motion.span>
          ) : (
            [0.55, 0.9, 0.7].map((w, i) => (
              <motion.span
                key={w}
                className={cn('h-1.5 origin-left rounded-full rtl:origin-right', i === 0 ? 'bg-primary/60' : 'bg-text-muted/25')}
                style={{ width: `${w * 100}%` }}
                initial={{ scaleX: 0 }}
                animate={
                  working
                    ? { scaleX: [0, 1, 1, 0], opacity: [1, 1, 1, 0] }
                    : busy
                      ? { scaleX: 1, opacity: [1, 0.35, 1] }
                      : { scaleX: 1, opacity: 1 }
                }
                transition={
                  working
                    ? { duration: 2.2, times: [0, 0.35, 0.85, 1], repeat: Infinity, delay: i * 0.14 }
                    : busy
                      ? { opacity: { duration: 2, repeat: Infinity } }
                      : { ...DRIFT, delay: 0.8 + i * 0.08 }
                }
              />
            ))
          )}
        </span>
      </motion.span>
    </div>
  );
}

const LAND = spring(0.5, 0.2);

/**
 * The end of the wizard: the tools fly into the site's window, its address is written, the
 * check draws. Plays once. The address opens the site.
 */
export function SiteLiveScene({ tools, url, onOpen }: { tools: readonly string[]; url: string; onOpen: () => void }) {
  const still = usePrefersReducedMotion();
  const shown = tools.slice(0, 6);
  const landed = 0.3 + shown.length * 0.09 + 0.2;
  return (
    <motion.div
      className="relative w-[420px] max-w-full rounded-2xl border border-border bg-surface"
      initial={{ opacity: 0, y: 24 }}
      animate={{ opacity: 1, y: 0 }}
      transition={REFLOW}
    >
      <motion.span
        aria-hidden
        className="pointer-events-none absolute -inset-px rounded-2xl border border-primary/60"
        initial={{ opacity: 0 }}
        animate={{ opacity: 1 }}
        transition={{ duration: 0.4, delay: landed }}
      />
      <div dir="ltr" className="flex items-center gap-1.5 border-b border-border px-3.5 py-2.5">
        <span aria-hidden className="size-2 shrink-0 rounded-full bg-text-muted/40" />
        <span aria-hidden className="size-2 shrink-0 rounded-full bg-text-muted/40" />
        <span aria-hidden className="size-2 shrink-0 rounded-full bg-text-muted/40" />
        <button
          type="button"
          onClick={onOpen}
          title={url}
          className="ms-2 flex min-w-0 flex-1 items-center gap-2 rounded-lg bg-background/70 px-3 py-1.5 font-mono text-sm text-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
        >
          <StatusDot state="running" />
          <motion.span
            className="min-w-0 truncate"
            initial={still ? false : { clipPath: 'inset(0 100% 0 0)' }}
            animate={{ clipPath: 'inset(0 0% 0 0)' }}
            transition={{ duration: 0.55, ease: 'easeOut', delay: 0.2 }}
          >
            {url}
          </motion.span>
        </button>
      </div>
      <div className="flex flex-col items-center gap-5 px-4 pb-5 pt-6" aria-hidden>
        <span className="relative flex size-14 items-center justify-center">
          {!still && (
            <motion.span
              className="absolute inset-0 rounded-full border-2 border-primary"
              initial={{ scale: 1, opacity: 0 }}
              animate={{ scale: 2.1, opacity: [0, 0.6, 0] }}
              transition={{ duration: 0.8, ease: 'easeOut', delay: landed + 0.1 }}
            />
          )}
          <motion.span
            className="flex size-14 items-center justify-center rounded-full bg-primary text-primary-foreground"
            initial={{ scale: 0, opacity: 0 }}
            animate={{ scale: 1, opacity: 1 }}
            transition={{ ...LAND, delay: landed }}
          >
            <DrawnCheck size={28} delay={landed + 0.12} />
          </motion.span>
        </span>
        <span className="flex items-center gap-2">
          {shown.map((id, i) => {
            const from = i - (shown.length - 1) / 2 || (i % 2 ? 0.5 : -0.5);
            return (
              <motion.span
                key={id}
                initial={{ opacity: 0, x: from * 110, y: 90 }}
                animate={{ opacity: 1, x: 0, y: 0 }}
                transition={{ ...LAND, delay: 0.3 + i * 0.09 }}
              >
                <NodeTile id={id} size={28} glow={false}>
                  <ToolLogo id={id} size={16} />
                </NodeTile>
              </motion.span>
            );
          })}
        </span>
      </div>
    </motion.div>
  );
}

/** A number that rolls to its next value. */
export function RollingCount({ value, children }: { value: number; children: ReactNode }) {
  return (
    <span className="relative inline-flex overflow-hidden">
      <AnimatePresence mode="popLayout" initial={false}>
        <motion.span key={value} initial={{ y: 12, opacity: 0 }} animate={{ y: 0, opacity: 1 }} exit={{ y: -12, opacity: 0 }} transition={SETTLE}>
          {children}
        </motion.span>
      </AnimatePresence>
    </span>
  );
}
