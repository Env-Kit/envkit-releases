import { useEffect, useRef, useState } from 'react';
import type { TFunction } from 'i18next';
import type { ConfirmOptions } from '@/lib/use-confirm';

/**
 * Page forms that hold unsaved edits. A form calls `useDirtyFlag(dirty)`; whoever is about
 * to unmount it (a tab bar, the router: components/LeaveGuard.tsx) asks `hasUnsavedEdits()` first
 * and lets the user keep editing. Dialogs have their own prompt (Modal); this is for forms that
 * live in a page.
 */
const dirtyForms = new Map<DirtyForm, () => void>();

/** One form's place in that list. */
export class DirtyForm {
  private text = '';

  /** What the form shows now: `text` stands for all its fields. */
  show(dirty: boolean, text: string, discard: () => void): void {
    this.text = text;
    if (dirty) dirtyForms.set(this, discard);
    else dirtyForms.delete(this);
  }

  /** `text` is stored, so leaving loses nothing. Anything typed since still counts. */
  stored(text: string): void {
    if (text === this.text) dirtyForms.delete(this);
  }

  gone(): void {
    dirtyForms.delete(this);
  }
}

/**
 * `onDiscard` runs when the user chose to throw the edits away, just before the form goes.
 *
 * A form is dirty until the page has read the saved value back, a second or two after the engine
 * stored it. A form that passes `text` (all its fields) calls the returned function as soon as the
 * engine took them: leaving in that time no longer asks. A save that fails never gets there.
 */
export function useDirtyFlag(dirty: boolean, onDiscard?: () => void, text = ''): () => void {
  const discard = useRef(onDiscard);
  discard.current = onDiscard;
  const [form] = useState(() => new DirtyForm());
  useEffect(() => {
    form.show(dirty, text, () => discard.current?.());
  }, [form, dirty, text]);
  useEffect(() => () => form.gone(), [form]);
  return () => form.stored(text);
}

export function hasUnsavedEdits(): boolean {
  return dirtyForms.size > 0;
}

export function discardUnsavedEdits(): void {
  for (const discard of dirtyForms.values()) discard();
  dirtyForms.clear();
}

/** The question asked before a page or a tab with unsaved edits is left. */
export function discardQuestion(t: TFunction): ConfirmOptions {
  return {
    title: t('common.discardChanges.title'),
    message: t('common.discardChanges.tabBody'),
    confirmLabel: t('common.discardChanges.discard'),
    variant: 'danger',
  };
}

/**
 * For a tab bar or a picker about to take forms off the page: true when nothing is unsaved, or when
 * the user chose to throw it away.
 */
export async function mayLeaveForms(confirm: (question: ConfirmOptions) => Promise<boolean>, t: TFunction): Promise<boolean> {
  if (!hasUnsavedEdits()) return true;
  if (!(await confirm(discardQuestion(t)))) return false;
  discardUnsavedEdits();
  return true;
}
