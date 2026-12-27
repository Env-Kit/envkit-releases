import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type MouseEvent, type SyntheticEvent } from 'react';
import { isPopupOpen } from './open-popups';

/** The bits of an event target the dirty check reads (duck-typed for tests). */
export interface FieldLike {
  tagName?: string;
  isContentEditable?: boolean;
  closest?: (selector: string) => unknown;
}

const FORM_FIELD_TAGS = new Set(['INPUT', 'TEXTAREA', 'SELECT']);

/** True when an input/change event came from something the user types or picks in. */
export function isFormFieldTarget(target: unknown): boolean {
  if (!target || typeof target !== 'object') return false;
  const el = target as FieldLike;
  return FORM_FIELD_TAGS.has((el.tagName ?? '').toUpperCase()) || el.isContentEditable === true;
}

/**
 * Custom pickers that hold a value without a native field: radio-card grids
 * (starter kits, frameworks, the rating stars), Dropdown options, switches.
 * Tabs and pressed-state buttons are left out: they navigate or toggle a view,
 * they don't hold anything the user would lose.
 */
const CHOICE_SELECTOR = ['radio', 'option', 'switch', 'checkbox', 'menuitemradio', 'menuitemcheckbox']
  .map((role) => `[role="${role}"]`)
  .join(',');

/** A Dropdown trigger whose list is open: Enter/Space on it picks an option. */
const OPEN_LISTBOX_TRIGGER = '[aria-haspopup="listbox"][aria-expanded="true"]';

function closestMatch(target: unknown, selector: string): boolean {
  if (!target || typeof target !== 'object') return false;
  const el = target as FieldLike;
  return typeof el.closest === 'function' && Boolean(el.closest(selector));
}

/** Around a choice that is no loss (which way to share, on a dialog's first step): it doesn't count as an edit. */
const NO_LOSS = '[data-choice-no-loss]';

/** True when a click landed on (or inside) a custom choice control. */
export function isChoiceClickTarget(target: unknown): boolean {
  return closestMatch(target, CHOICE_SELECTOR) && !closestMatch(target, NO_LOSS);
}

/**
 * True when a key on this target picks a value: Enter/Space on a choice or an open Dropdown, an
 * arrow / Home / End in a radio group (moving there selects).
 */
export function isChoiceKeyTarget(target: unknown, key: string): boolean {
  if (closestMatch(target, NO_LOSS)) return false;
  if (key.startsWith('Arrow') || key === 'Home' || key === 'End') return closestMatch(target, '[role="radio"]');
  if (key !== 'Enter' && key !== ' ') return false;
  return closestMatch(target, CHOICE_SELECTOR) || closestMatch(target, OPEN_LISTBOX_TRIGGER);
}

/**
 * Should a click on the dimmed backdrop close the dialog? Only when the user
 * hasn't changed any field since it opened — a stray click must never wipe what
 * they typed (Escape and the explicit Close/Cancel buttons still close) — and
 * only when the press both started and ended on the backdrop itself: selecting
 * text in a field and releasing the mouse past the panel's edge fires `click` on
 * the backdrop too, and that is not a request to close. A press that closes an
 * open list or menu is that list's alone (`popupWasOpen`).
 */
export function shouldDismissOnBackdrop(s: {
  dirty: boolean;
  pressStartedOnBackdrop: boolean;
  clickOnBackdrop: boolean;
  popupWasOpen?: boolean;
}): boolean {
  return !s.dirty && !s.popupWasOpen && s.pressStartedOnBackdrop && s.clickOnBackdrop;
}

/** What Escape does in a dialog. */
export type EscapeAction = 'close' | 'confirm' | 'keep';

/**
 * Escape on a dialog: an untouched one closes at once; one whose fields changed
 * asks "Discard changes?" first, so a reflexive Escape can't wipe what was
 * typed; Escape while that question is showing answers "Keep editing".
 */
export function escapeAction(s: { dirty: boolean; confirming: boolean }): EscapeAction {
  if (s.confirming) return 'keep';
  return s.dirty ? 'confirm' : 'close';
}

/**
 * Dismissal for a dialog (backdrop click + Escape). Spread `backdropProps` on
 * the element whose click closes the dialog and `panelProps` on the dialog
 * panel (input and change events bubble up to it from every field inside, and
 * clicks/keys on custom choice controls are caught on the way down).
 * Call `onEscape` from the dialog's Escape handler; while `confirmingDiscard`
 * is true render <DiscardChangesPrompt> wired to `keepEditing` / `discard`.
 * `markClean` forgets earlier edits (e.g. after a successful send). The dirty
 * flag and the prompt reset each time the dialog opens or closes.
 * Pass `guardChanges: false` while the dialog holds nothing to lose: a control in
 * it only changes the view, so every way of closing closes at once.
 * Pass `changed` when the form knows itself whether something typed would be lost (it compares
 * with what it opened with): that answer is used instead of the events seen here.
 */
export function useBackdropDismiss(
  open: boolean,
  onDismiss: () => void,
  { guardChanges = true, changed }: { guardChanges?: boolean; changed?: boolean } = {},
) {
  const dirty = useRef(false);
  const pressStartedOnBackdrop = useRef(false);
  const popupWasOpen = useRef(false);
  const [confirmingDiscard, setConfirmingDiscard] = useState(false);
  const confirmingRef = useRef(false);
  const focusBeforePrompt = useRef<Element | null>(null);
  const dismissRef = useRef(onDismiss);
  dismissRef.current = onDismiss;
  const guardRef = useRef(guardChanges);
  guardRef.current = guardChanges;
  const changedRef = useRef(changed);
  changedRef.current = changed;
  const isDirty = useCallback(() => guardRef.current && (changedRef.current ?? dirty.current), []);

  const setConfirming = useCallback((v: boolean) => {
    confirmingRef.current = v;
    setConfirmingDiscard(v);
  }, []);

  useEffect(() => {
    if (open) dirty.current = false;
    setConfirming(false);
  }, [open, setConfirming]);

  // Read on the window, on the way down: before the list's own outside-click handler closes it.
  useEffect(() => {
    if (!open) return;
    const onPress = () => {
      popupWasOpen.current = isPopupOpen();
    };
    window.addEventListener('mousedown', onPress, true);
    return () => window.removeEventListener('mousedown', onPress, true);
  }, [open]);

  const markDirty = useCallback((e: SyntheticEvent) => {
    if (isFormFieldTarget(e.target)) dirty.current = true;
  }, []);

  // Capture phase: these run before the control's own handler and never clash
  // with a caller's onClick/onKeyDown on the panel (Modal's stopPropagation).
  const markChoiceClick = useCallback((e: MouseEvent) => {
    if (isChoiceClickTarget(e.target)) dirty.current = true;
  }, []);

  const markChoiceKey = useCallback((e: KeyboardEvent) => {
    if (isChoiceKeyTarget(e.target, e.key)) dirty.current = true;
  }, []);

  const markClean = useCallback(() => {
    dirty.current = false;
  }, []);

  const onMouseDown = useCallback((e: MouseEvent) => {
    pressStartedOnBackdrop.current = e.target === e.currentTarget;
    popupWasOpen.current ||= isPopupOpen();
  }, []);

  const onClick = useCallback((e: MouseEvent) => {
    const startedHere = pressStartedOnBackdrop.current;
    pressStartedOnBackdrop.current = false;
    const popup = popupWasOpen.current;
    popupWasOpen.current = false;
    if (
      shouldDismissOnBackdrop({
        dirty: isDirty(),
        pressStartedOnBackdrop: startedHere,
        clickOnBackdrop: e.target === e.currentTarget,
        popupWasOpen: popup,
      })
    ) {
      dismissRef.current();
    }
  }, [isDirty]);

  const keepEditing = useCallback(() => {
    setConfirming(false);
    // The field is `inert` until this update commits, and inert elements refuse
    // focus — hand it back on the next tick.
    const previous = focusBeforePrompt.current;
    focusBeforePrompt.current = null;
    window.setTimeout(() => {
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus({ preventScroll: true });
    }, 0);
  }, [setConfirming]);

  const discard = useCallback(() => {
    focusBeforePrompt.current = null;
    setConfirming(false);
    dismissRef.current();
  }, [setConfirming]);

  const onEscape = useCallback(() => {
    const action = escapeAction({ dirty: isDirty(), confirming: confirmingRef.current });
    if (action === 'keep') {
      keepEditing();
    } else if (action === 'confirm') {
      focusBeforePrompt.current = document.activeElement;
      setConfirming(true);
    } else {
      dismissRef.current();
    }
  }, [isDirty, keepEditing, setConfirming]);

  return {
    backdropProps: { onMouseDown, onClick },
    panelProps: {
      onInput: markDirty,
      onChange: markDirty,
      onClickCapture: markChoiceClick,
      onKeyDownCapture: markChoiceKey,
    },
    onEscape,
    confirmingDiscard,
    keepEditing,
    discard,
    markClean,
  };
}
