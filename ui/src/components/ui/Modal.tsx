import { useEffect, useRef, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { AnimatePresence, motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { DiscardChangesPrompt } from '@/components/ui/DiscardChangesPrompt';
import { useBackdropDismiss } from '@/lib/use-backdrop-dismiss';
import { useDialogMotion } from '@/lib/use-dialog-motion';
import { cn } from '@/lib/utils';

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"]), [contenteditable="true"]';

/** The Tab stops inside, in order. A `tabindex="-1"` control (the radios not chosen) is one only while it has focus. */
export function focusableIn(root: HTMLElement): HTMLElement[] {
  return Array.from(root.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(
    (el) => !el.closest('[hidden], [inert]') && (el.tabIndex !== -1 || el === document.activeElement),
  );
}

/**
 * Where Tab should land to keep focus inside a dialog: the index to focus, or
 * null to let the browser move focus normally. `active` is the focused item's
 * index (-1 = focus is on the panel itself or outside the list). With nothing
 * focusable, 0 is returned and the caller keeps focus on the panel.
 */
export function trapTabIndex(count: number, active: number, shift: boolean): number | null {
  if (count === 0) return 0;
  if (active === -1) return shift ? count - 1 : 0;
  if (shift && active === 0) return count - 1;
  if (!shift && active === count - 1) return 0;
  return null;
}

export function Modal({
  open,
  onClose,
  title,
  children,
  className,
  guardChanges = true,
  changed,
  focusPanel = false,
  heading,
  side = false,
}: {
  open: boolean;
  onClose: () => void;
  title: string;
  children: ReactNode;
  /** Override the panel width/etc. Defaults to `max-w-md`. */
  className?: string;
  /** False while nothing here can be lost (an informational panel): no "Discard changes?". */
  guardChanges?: boolean;
  /**
   * Whether closing now would lose something typed, when the form can tell (it compares with what it
   * opened with). Left out, any edit since the dialog opened counts.
   */
  changed?: boolean;
  /**
   * Open with focus on the dialog itself instead of its first control (the close button), so a
   * dialog that opens from a click shows no focus ring; Tab still reaches the first control.
   */
  focusPanel?: boolean;
  /** Replaces the visible title row's text (e.g. a logo + wordmark); `title` still names the dialog. */
  heading?: ReactNode;
  /** A sheet at the inline end of the window (a detail drawer) instead of a centred dialog. */
  side?: boolean;
}) {
  const { t } = useTranslation();
  const panelRef = useRef<HTMLDivElement>(null);

  // A backdrop click closes the dialog only until a field inside it changes, so
  // a misclick can't wipe typed text; Escape then asks "Discard changes?" first
  // (Close/Cancel always close).
  const { backdropProps, panelProps, onEscape, confirmingDiscard, keepEditing, discard } = useBackdropDismiss(
    open,
    onClose,
    { guardChanges, changed },
  );

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      // A control inside the dialog (an open Dropdown) that handled the key
      // itself marks it handled — Escape then closes only that control.
      if (e.defaultPrevented) return;
      if (e.key !== 'Escape' && e.key !== 'Tab') return;
      const panel = panelRef.current;
      // A dialog stacked on top of this one owns Escape and Tab.
      const active = document.activeElement;
      const owner = active instanceof Element ? active.closest('[aria-modal="true"]') : null;
      if (owner && panel && owner !== panel) return;
      if (e.key === 'Escape') {
        onEscape();
        return;
      }
      if (!panel) return;
      const items = focusableIn(panel);
      const idx = active instanceof HTMLElement ? items.indexOf(active) : -1;
      const next = trapTabIndex(items.length, idx, e.shiftKey);
      if (next === null) return;
      e.preventDefault();
      (items[next] ?? panel).focus();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onEscape]);

  // Remember what had focus when the dialog opened. Read during render: an
  // `autoFocus` field inside the panel grabs focus in the commit, before any
  // effect runs, so an effect would only ever see that field.
  const returnFocusRef = useRef<Element | null>(null);
  if (open && returnFocusRef.current === null) returnFocusRef.current = document.activeElement ?? document.body;

  // Move focus into the dialog on open (leaving an autoFocus field alone) and
  // hand it back to whatever had it before once the dialog closes.
  useEffect(() => {
    if (!open) return;
    const panel = panelRef.current;
    if (panel && !panel.contains(document.activeElement)) {
      ((focusPanel ? null : focusableIn(panel)[0]) ?? panel).focus({ preventScroll: true });
    }
    return () => {
      const previous = returnFocusRef.current;
      returnFocusRef.current = null;
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus({ preventScroll: true });
    };
  }, [open, focusPanel]);

  const motionProps = useDialogMotion(side);

  // Rendered into <body>: a page whose container animates with a transform (the Servers page's
  // entrance) makes `position: fixed` relative to that container, so the dialog was cut off at
  // the window's edge instead of centered over it.
  const tree = (
    <AnimatePresence>
      {open && (
        <motion.div
          // Top padding clears the app's own title bar; the panel is capped to the
          // space left so a tall dialog scrolls instead of running off both edges.
          className={cn(
            'fixed inset-0 z-[var(--z-modal)] flex bg-scrim',
            side ? 'items-stretch justify-end pt-[var(--titlebar-h)]' : 'items-center justify-center p-4 pt-[calc(var(--titlebar-h)+1rem)]',
          )}
          {...motionProps.overlay}
          {...backdropProps}
        >
          <motion.div
            ref={panelRef}
            tabIndex={-1}
            role="dialog"
            aria-modal="true"
            aria-label={title}
            className={cn(
              'relative flex max-h-full w-full flex-col overflow-hidden border border-border bg-popover shadow-2xl outline-none',
              side ? 'h-full rounded-none border-y-0 border-e-0 sm:rounded-s-xl' : 'rounded-xl',
              className ?? (side ? 'max-w-xl' : 'max-w-md'),
            )}
            {...motionProps.panel}
            onClick={(e) => e.stopPropagation()}
            {...panelProps}
          >
            <div inert={confirmingDiscard} className="flex shrink-0 items-start gap-3 pb-4 pe-3 ps-6 pt-6">
              {heading ? <div className="min-w-0 flex-1">{heading}</div> : <h3 className="min-w-0 flex-1 text-lg font-semibold">{title}</h3>}
              {/* Esc and a click outside already close it; this is the visible way.
                  Same path as Escape, so a dirty form still asks "Discard changes?". */}
              <button
                type="button"
                aria-label={t('titlebar.close')}
                title={t('titlebar.close')}
                onClick={onEscape}
                className="-mt-1.5 inline-flex size-8 shrink-0 items-center justify-center rounded-md text-text-muted transition-colors hover:bg-surface-raised hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
              >
                <Icon name="dismiss" size={16} aria-hidden />
              </button>
            </div>
            <div inert={confirmingDiscard} className="min-h-0 flex-1 overflow-y-auto overflow-x-hidden px-6 pb-6">
              {children}
            </div>
            <DiscardChangesPrompt open={confirmingDiscard} onKeep={keepEditing} onDiscard={discard} />
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
  // No real DOM (server-side render in tests, a stubbed document): render in place.
  const body = typeof document === 'undefined' ? null : (document.body as HTMLElement | null | undefined);
  return body && typeof body.appendChild === 'function' ? createPortal(tree, body) : tree;
}
