import {
  createContext,
  memo,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { AnimatePresence, motion, type PanInfo } from 'motion/react';
import { useTranslation } from 'react-i18next';
import type { TFunction } from 'i18next';
import { cn } from '@/lib/utils';
import { Icon, type IconName } from '@/components/Icon';
import { Spinner } from '@/components/ui/primitives';
import { Anim } from '@/components/ui/Anim';
import { calmNoticeTone, errorToastIsReported, isCleanExitNotice } from '@shared/environment-errors';
import { fromEnvironmentError } from '@/lib/pretty-error';
import { textWasReported } from '@/lib/reported-errors';
import { ltr, ltrList } from '@/lib/bidi';
import { usePrefersReducedMotion } from '@/lib/use-prefers-reduced-motion';
import { APP_CONTROL_SETTINGS_URL, isAppControlBlock } from '@/lib/app-control';

/**
 * The one toast system. Stacked at the bottom inline-end corner (bottom-right
 * in LTR, bottom-left in RTL), at most {@link MAX_VISIBLE} at once: a new one
 * pushes out the oldest finished one (a running task's toast stays). Hovering or focusing
 * the stack pauses every timer; a toast closes on its × button, Escape, or a
 * sideways swipe toward the edge. Tone is meaning only (success / info /
 * warning / error / pending), carried by an icon AND the tint, never colour
 * alone. Errors are announced assertively (role="alert"), the rest politely.
 */

type ToastTone = 'ok' | 'err' | 'warn' | 'info' | 'pending';

/** `envkit:warning`'s detail: the engine's English message, and optionally its i18n key with
 *  params, a page to open (`route`, a hash route) and the button's label key. */
interface WarningDetail {
  message?: unknown;
  key?: unknown;
  params?: Record<string, unknown>;
  route?: unknown;
  actionKey?: unknown;
  /** 'info' for news that is no problem (a site followed its renamed folder). */
  tone?: unknown;
}

export interface ToastAction {
  label: string;
  onClick: () => void;
}

interface ToastItem {
  id: number;
  tone: ToastTone;
  text: string;
  /** Error toasts: show "our team has been notified" (false for expected conditions telemetry filters). */
  reported: boolean;
  /** One follow-up the user can take (e.g. "Open AI page"); the provider sits outside the router, so the caller navigates. */
  action?: ToastAction;
  /** Stays until closed (no timer): a failure the user may want to read, e.g. a failed deploy. */
  sticky?: boolean;
  /** Pending toasts: the latest progress line, small, under the title. */
  detail?: string;
  /** Bumped when a pending toast resolves, so its timer restarts. */
  rev: number;
}

interface ErrorOpts {
  reported?: boolean;
  action?: ToastAction;
  /** Stays until closed (a failure worth reading; keep it for those, never for routine errors). */
  sticky?: boolean;
}

/** A long task's toast: shows a calm indeterminate bar until it is resolved in place. */
export interface ToastHandle {
  /** Replaces the small progress line under a pending toast's title. */
  detail: (line: string) => void;
  success: (message: string) => void;
  error: (message: string, opts?: ErrorOpts) => void;
  info: (message: string) => void;
  dismiss: () => void;
}

interface NoticeOpts {
  action?: ToastAction;
  /** Stays until closed: the user has something left to do. */
  sticky?: boolean;
}

interface ToastApi {
  success: (message: string, opts?: NoticeOpts) => void;
  /**
   * `reported: false` for an expected condition that error telemetry filters, so the "notified" line would be untrue.
   * Default: only when the text came from an error envkitd reported (lib/reported-errors), unless it is an
   * environment problem on the user's machine (cmd AutoRun, a foreign program on the port, permissions, `[diag]` facts — `errorToastIsReported`).
   */
  error: (message: string, opts?: ErrorOpts) => void;
  info: (message: string, opts?: NoticeOpts) => void;
  warning: (message: string, opts?: NoticeOpts) => void;
  /**
   * In-progress work. The toast stays (with an indeterminate bar) until the
   * returned handle resolves it, which turns the SAME toast into the outcome
   * instead of stacking a second one.
   */
  pending: (message: string) => ToastHandle;
}

/** Whether an error toast says "our team has been notified" (`ErrorOpts.reported` not given):
 *  the text belongs to an error envkitd reported, and not to a problem on the user's machine. */
export function toastReported(text: string): boolean {
  return textWasReported(text) && errorToastIsReported(text) && !fromEnvironmentError(text);
}

export function warningTone(d: WarningDetail | undefined): ToastTone {
  return d?.tone === 'info' ? 'info' : 'warn';
}

/** The text of an `envkit:warning`, translated when it has a key; null when it has none. File
 *  names in its params (`path`, and lists) stay readable in right-to-left text. */
export function warningText(d: WarningDetail | undefined, tr: TFunction): string | null {
  const m = d?.message;
  if (typeof m !== 'string') return null;
  if (typeof d?.key !== 'string') return m;
  const params = Object.fromEntries(
    Object.entries(d.params ?? {}).map(([k, v]) => [k, Array.isArray(v) ? ltrList(v.map(String)) : k === 'path' ? ltr(String(v)) : v]),
  );
  return tr(d.key, { ...params, defaultValue: m });
}

/** A pending toast's progress line replaced; the same array when nothing changes (no re-render). */
export function applyToastDetail<T extends { id: number; tone: string; detail?: string }>(list: T[], id: number, line: string): T[] {
  const hit = list.find((t) => t.id === id);
  if (!hit || hit.tone !== 'pending' || (hit.detail ?? '') === line) return list;
  return list.map((t) => (t.id === id ? { ...t, detail: line } : t));
}

const TOAST_DURATION_MS = 4200;
// Errors carry a reassurance line and are worth reading — give them longer.
const ERROR_DURATION_MS = 7500;
// A pending toast nobody resolves (a caller that threw past its handle) still goes away.
const PENDING_SAFETY_MS = 10 * 60_000;
const MAX_VISIBLE = 3;
const SWIPE_DISMISS_PX = 72;

const ToastContext = createContext<ToastApi | null>(null);

const TONE: Record<ToastTone, { icon: IconName | null; className: string }> = {
  ok: { icon: 'check', className: 'text-success' },
  err: { icon: 'levelError', className: 'text-danger' },
  warn: { icon: 'levelWarning', className: 'text-warning' },
  info: { icon: 'levelInfo', className: 'text-accent' },
  pending: { icon: null, className: 'text-text-secondary' },
};

/** The engine's "couldn't write the hosts file" warning (engine.rs hosts_warning): it names every
 *  site it is about, so the next one says all the earlier one said. */
const HOSTS_WARNING_RE = /won't open in the browser until .+ maps them to 127\.0\.0\.1\.$/;

/**
 * Whether toast `a` says nothing that `b` doesn't: the same text, the same failure without the
 * action's name in front ("Install Mailpit: …" from the button, "…" from the install itself), or
 * an earlier hosts file warning.
 */
export function saidBy(a: Pick<ToastItem, 'tone' | 'text'>, b: Pick<ToastItem, 'tone' | 'text'>): boolean {
  if (a.tone !== b.tone) return false;
  if (a.text === b.text) return true;
  if (a.tone === 'err') return b.text.endsWith(`: ${a.text}`);
  return a.tone === 'warn' && HOSTS_WARNING_RE.test(a.text) && HOSTS_WARNING_RE.test(b.text);
}

/** The stack with `item` on it: once per message (a double click, a retry loop, two sources of one
 *  failure must not fill it with copies). */
export function withToast<T extends Pick<ToastItem, 'id' | 'tone' | 'text'>>(list: T[], item: T): T[] {
  const others = list.filter((t) => t.id !== item.id);
  if (others.some((t) => t.text !== item.text && item.tone === 'err' && saidBy(item, t))) return others;
  const kept = others.filter((t) => !saidBy(t, item));
  // A toast that turned into its outcome keeps its place.
  const at = list.findIndex((t) => t.id === item.id);
  if (at === -1) return [...kept, item];
  const before = list.slice(0, at).filter((t) => kept.includes(t)).length;
  return [...kept.slice(0, before), item, ...kept.slice(before)];
}

/** Keep at most MAX_VISIBLE: drop the oldest finished toasts first, a sticky one next, a running task's last. */
function capStack(list: ToastItem[]): ToastItem[] {
  const out = [...list];
  while (out.length > MAX_VISIBLE) {
    let i = out.findIndex((t) => t.tone !== 'pending' && !t.sticky);
    if (i === -1) i = out.findIndex((t) => t.tone !== 'pending');
    out.splice(i === -1 ? 0 : i, 1);
  }
  return out;
}

/**
 * What a toast's timer leaves when it stops. A pause (same toast, `sameRev`) keeps the time that
 * is left, at least 0.8 s. A pending toast that resolved (`rev` changed) keeps the outcome's own
 * time, already set by the render: the pending ~10 min safety must not overwrite it.
 */
export function timeLeftAfterStop(sameRev: boolean, left: number, elapsed: number, current: number | null): number | null {
  return sameRev ? Math.max(800, left - elapsed) : current;
}

/** How long a toast stays; null = until closed (sticky). */
export function ttlFor(t: Pick<ToastItem, 'tone' | 'text' | 'sticky' | 'action'>): number | null {
  if (t.sticky && t.tone !== 'pending') return null;
  if (t.tone === 'pending') return PENDING_SAFETY_MS;
  return t.tone === 'err' || t.tone === 'warn' || t.action || t.text.length > 120 ? ERROR_DURATION_MS : TOAST_DURATION_MS;
}

export function ToastProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const seq = useRef(0);

  const dismiss = useCallback((id: number) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);

  const push = useCallback(
    (tone: ToastTone, message: string, reported = true, action?: ToastAction, sticky = false): number | null => {
      const text = String(message ?? '').trim();
      if (!text) return null;
      const id = ++seq.current;
      setToasts((prev) => capStack(withToast(prev, { id, tone, text, reported, action, sticky, rev: 0 })));
      return id;
    },
    [],
  );

  const resolve = useCallback(
    (id: number, tone: ToastTone, message: string, reported = true, action?: ToastAction, sticky = false) => {
      const text = String(message ?? '').trim();
      setToasts((prev) => {
        const own = prev.find((t) => t.id === id);
        if (!text) return own ? prev.filter((t) => t.id !== id) : prev;
        // Already closed by the user: the outcome still deserves a toast.
        return capStack(withToast(prev, { id, tone, text, reported, action, sticky, rev: own ? own.rev + 1 : 0 }));
      });
    },
    [],
  );

  // Windows refusing one of EnvKit's programs (Smart App Control / App Control policy): an
  // error toast gets a button to the Windows Security page where the user can act on it.
  const { t: tr } = useTranslation();

  // A warning the engine bridge raises outside any page (the Rust build's phpMyAdmin: its
  // web server didn't reload; Tomcat started on a free port). Electron never sends it. With a
  // `key` it is shown translated, with a `route` it gets a button to that page.
  useEffect(() => {
    const onWarning = (e: Event) => {
      const d = (e as CustomEvent<WarningDetail>).detail;
      const text = warningText(d, tr);
      if (text === null) return;
      const route = typeof d.route === 'string' && d.route.startsWith('/') && typeof d.actionKey === 'string' ? d.route : undefined;
      const action = route
        ? { label: tr(String(d.actionKey)), onClick: () => (window.location.hash = `#${route}`) }
        : undefined;
      push(warningTone(d), text, typeof d.key !== 'string', action);
    };
    window.addEventListener('envkit:warning', onWarning);
    return () => window.removeEventListener('envkit:warning', onWarning);
  }, [push, tr]);

  const appControlAction = useCallback(
    (m: string, action?: ToastAction): ToastAction | undefined => {
      if (action) return action;
      const api = typeof window !== 'undefined' ? window.envkit : undefined;
      if (!api || api.platform !== 'win32' || !isAppControlBlock(m)) return undefined;
      return {
        label: tr('runtime.openAppControl'),
        onClick: () => void api.shell.openExternal(APP_CONTROL_SETTINGS_URL).catch(() => {}),
      };
    },
    [tr],
  );

  const api = useMemo<ToastApi>(() => {
    const errorTone = (m: string, opts?: ErrorOpts): [ToastTone, boolean] => {
      const text = String(m ?? '');
      // A site process whose command finished by itself did its job; a calm notice, not a red error.
      if (isCleanExitNotice(text)) return ['info', false];
      const calm = calmNoticeTone(text);
      if (calm) return [calm, false];
      return ['err', opts?.reported ?? toastReported(text)];
    };
    return {
      success: (m, opts) => void push('ok', m, true, opts?.action, opts?.sticky),
      error: (m, opts) => {
        const [tone, reported] = errorTone(m, opts);
        push(tone, m, reported, appControlAction(m, opts?.action), opts?.sticky === true);
      },
      info: (m, opts) => void push('info', m, true, opts?.action, opts?.sticky),
      warning: (m, opts) => void push('warn', m, true, opts?.action, opts?.sticky),
      pending: (m) => {
        const id = push('pending', m) ?? ++seq.current;
        return {
          detail: (line) => {
            const d = String(line ?? '').trim();
            setToasts((prev) => applyToastDetail(prev, id, d));
          },
          success: (msg) => resolve(id, 'ok', msg),
          error: (msg, opts) => {
            const [tone, reported] = errorTone(msg, opts);
            resolve(id, tone, msg, reported, appControlAction(msg, opts?.action), opts?.sticky === true);
          },
          info: (msg) => resolve(id, 'info', msg),
          dismiss: () => dismiss(id),
        };
      },
    };
  }, [push, resolve, dismiss, appControlAction]);

  return (
    <ToastContext.Provider value={api}>
      {children}
      <ToastViewport toasts={toasts} onDismiss={dismiss} />
    </ToastContext.Provider>
  );
}

/** What holds the stack's timers: the pointer over it, or keyboard focus inside it. */
export interface StackHold {
  hovered: boolean;
  focused: boolean;
}

export type StackHoldEvent = 'enter' | 'leave' | 'focus' | 'blur' | 'dismiss' | 'empty';

/**
 * The stack's hold after an event. Closing a toast lets go of both: its × (or the action
 * button, or Escape) had the focus, and the element leaves the DOM with it — Chromium (Windows'
 * WebView2, Electron) focuses a clicked button, and the blur of a removed element never reaches
 * the list's onBlur, so the focus hold stayed on and every toast left in the stack stayed up
 * until closed by hand (#203). The next pointer move or focus inside the stack holds it again.
 */
export function nextStackHold(s: StackHold, e: StackHoldEvent): StackHold {
  switch (e) {
    case 'enter':
      return s.hovered ? s : { ...s, hovered: true };
    case 'leave':
      return s.hovered ? { ...s, hovered: false } : s;
    case 'focus':
      return s.focused ? s : { ...s, focused: true };
    case 'blur':
      return s.focused ? { ...s, focused: false } : s;
    case 'dismiss':
    case 'empty':
      return s.hovered || s.focused ? { hovered: false, focused: false } : s;
  }
}

function ToastViewport({ toasts, onDismiss }: { toasts: ToastItem[]; onDismiss: (id: number) => void }) {
  const [{ hovered, focused }, hold] = useReducer(nextStackHold, { hovered: false, focused: false });
  const [hidden, setHidden] = useState(() => typeof document !== 'undefined' && document.hidden);

  // Timers don't run while the window is hidden: the user would miss the toast.
  useEffect(() => {
    const onVis = () => setHidden(document.hidden);
    document.addEventListener('visibilitychange', onVis);
    return () => document.removeEventListener('visibilitychange', onVis);
  }, []);
  // Closing a toast with × removes the element under the pointer (the list may
  // never get its pointerleave) and the focused button (its blur never reaches
  // the list): un-pause, and the next pointer move or focus inside pauses again.
  const dismissFromStack = useCallback(
    (id: number) => {
      hold('dismiss');
      onDismiss(id);
    },
    [onDismiss],
  );
  useEffect(() => {
    if (toasts.length === 0) hold('empty');
  }, [toasts.length]);

  return (
    // Each toast is its own live region (role="status" polite, role="alert"
    // assertive); the list itself is not, or a toast would be read twice.
    <ol
      data-toast-stack
      onPointerEnter={() => hold('enter')}
      onPointerMove={() => hold('enter')}
      onPointerLeave={() => hold('leave')}
      onFocus={() => hold('focus')}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) hold('blur');
      }}
      className="pointer-events-none fixed bottom-4 end-4 z-[var(--z-toast)] m-0 flex w-[22rem] max-w-[calc(100vw-2rem)] list-none flex-col gap-2 p-0"
    >
      <AnimatePresence initial={false}>
        {toasts.map((t) => (
          <ToastCard key={t.id} toast={t} paused={hovered || focused || hidden} onDismiss={dismissFromStack} />
        ))}
      </AnimatePresence>
    </ol>
  );
}

const ToastCard = memo(function ToastCard({
  toast: t,
  paused,
  onDismiss,
}: {
  toast: ToastItem;
  paused: boolean;
  onDismiss: (id: number) => void;
}) {
  const { t: tr, i18n } = useTranslation();
  // The OS setting or Settings → Performance → Reduce visual effects.
  const still = usePrefersReducedMotion();
  const rtl = i18n.dir() === 'rtl';
  const tone = TONE[t.tone];

  // Per-toast timer that pauses (keeping what is left) and restarts when a
  // pending toast resolves (`rev`).
  const remaining = useRef(ttlFor(t));
  const rev = useRef(t.rev);
  if (rev.current !== t.rev) {
    rev.current = t.rev;
    remaining.current = ttlFor(t);
  }
  useEffect(() => {
    if (paused || remaining.current === null) return;
    const started = Date.now();
    const left = remaining.current;
    const timerRev = t.rev;
    const timer = window.setTimeout(() => onDismiss(t.id), left);
    return () => {
      window.clearTimeout(timer);
      // Only a pause keeps what is left. When a pending toast resolves, the render above has
      // already set the outcome's own time: the pending timer's ~10 min safety must not
      // overwrite it ("Domain saved." stayed up for 10 minutes).
      remaining.current = timeLeftAfterStop(rev.current === timerRev, left, Date.now() - started, remaining.current);
    };
  }, [paused, t.id, t.rev, onDismiss]);

  // Toward the edge it sits on: right in LTR, left in RTL.
  const outward = rtl ? -1 : 1;
  const onDragEnd = (_: unknown, info: PanInfo) => {
    if (info.offset.x * outward > SWIPE_DISMISS_PX || info.velocity.x * outward > 600) onDismiss(t.id);
  };

  return (
    <motion.li
      layout={still ? false : 'position'}
      initial={still ? { opacity: 0 } : { opacity: 0, y: 12, scale: 0.98 }}
      animate={{ opacity: 1, y: 0, scale: 1, x: 0 }}
      exit={still ? { opacity: 0 } : { opacity: 0, scale: 0.98, transition: { duration: 0.12, ease: 'easeIn' } }}
      transition={{ duration: still ? 0 : 0.18, ease: [0.23, 1, 0.32, 1] }}
      drag={still ? false : 'x'}
      dragDirectionLock
      dragSnapToOrigin
      dragElastic={rtl ? { left: 0.6, right: 0.05 } : { left: 0.05, right: 0.6 }}
      dragConstraints={{ left: 0, right: 0 }}
      onDragEnd={onDragEnd}
      role={t.tone === 'err' ? 'alert' : 'status'}
      aria-atomic="true"
      onKeyDown={(e) => {
        if (e.key === 'Escape') onDismiss(t.id);
      }}
      className={cn(
        'group pointer-events-auto relative flex min-w-0 touch-pan-y items-start gap-3 overflow-hidden rounded-lg border border-border bg-popover py-3 ps-3.5 pe-2 text-sm text-popover-foreground',
        'shadow-[0_1px_2px_rgba(0,0,0,0.06),0_8px_24px_-12px_rgba(0,0,0,0.35)]',
      )}
    >
      <span className={cn('mt-px flex size-4 shrink-0 items-center justify-center', tone.className)} aria-hidden>
        {t.tone === 'ok' ? (
          // A success (a service started, an install finished): the check draws in once.
          <Anim name="success" size={16} fallback={<Icon name="check" size={16} />} />
        ) : tone.icon ? (
          <Icon name={tone.icon} size={16} />
        ) : (
          <Spinner className="size-4" />
        )}
      </span>
      {/* Long unbreakable text (registry keys, paths, URLs) wraps instead of
          running out of the card. */}
      <div className="selectable min-w-0 flex-1 break-words [overflow-wrap:anywhere]">
        <p className="m-0 leading-5">{t.text}</p>
        {t.tone === 'pending' && t.detail && (
          <p className="m-0 mt-0.5 text-xs leading-4 text-text-secondary">{t.detail}</p>
        )}
        {t.tone === 'err' && t.reported && (
          <p className="m-0 mt-1 text-xs leading-4 text-text-secondary">{tr('toast.errorReported')}</p>
        )}
        {t.action && (
          <button
            type="button"
            onClick={() => {
              onDismiss(t.id);
              t.action?.onClick();
            }}
            className="mt-2 inline-flex h-7 items-center rounded-md border border-border bg-surface px-2.5 text-xs font-medium text-foreground transition-colors hover:bg-surface-raised focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
          >
            {t.action.label}
          </button>
        )}
      </div>
      <button
        type="button"
        onClick={() => onDismiss(t.id)}
        aria-label={tr('toast.close')}
        title={tr('toast.close')}
        className={cn(
          'flex size-6 shrink-0 items-center justify-center rounded-md text-text-muted transition-[opacity,background-color,color] duration-150 hover:bg-surface-raised hover:text-foreground focus-visible:opacity-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
          // Errors keep the close visible; the rest show it on hover/focus.
          t.tone === 'err' ? 'opacity-100' : 'opacity-0 group-hover:opacity-100 group-focus-within:opacity-100',
        )}
      >
        <Icon name="dismiss" size={14} />
      </button>
      {t.tone === 'pending' && (
        <span aria-hidden className="absolute inset-x-0 bottom-0 h-0.5 overflow-hidden bg-surface-raised">
          <span className="block h-full w-1/3 bg-primary animate-progress-indeterminate" />
        </span>
      )}
    </motion.li>
  );
});

export function useToast(): ToastApi {
  const ctx = useContext(ToastContext);
  if (!ctx) throw new Error('useToast must be used within ToastProvider');
  return ctx;
}
