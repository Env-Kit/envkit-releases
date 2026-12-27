import { useEffect, type RefObject } from 'react';
import type { IconName } from '@/components/Icon';

/** One entry of the app's right-click menu. */
export interface ContextAction {
  id: string;
  label: string;
  icon?: IconName;
  danger?: boolean;
  disabled?: boolean;
  /** Its keyboard shortcut as shown at the end of the item (e.g. "Ctrl+C", "⌘C"). */
  shortcut?: string;
  /** Starts a new group (a separator line above it). */
  separatorBefore?: boolean;
  /** A new feature's dot next to the label (the caller marks it seen in onSelect). */
  isNew?: boolean;
  onSelect: () => void;
}

/**
 * Which element offers which actions on right-click. A row or card registers a
 * getter (read at click time, so the actions are always current); the menu walks
 * up from the clicked element to the nearest registered one.
 */
const registry = new WeakMap<Element, () => ContextAction[]>();

export function registerContextActions(el: Element, get: () => ContextAction[]): () => void {
  registry.set(el, get);
  return () => {
    if (registry.get(el) === get) registry.delete(el);
  };
}

/** The actions of the nearest registered ancestor of `target` (itself included). */
export function contextActionsFor(target: Element | null): ContextAction[] {
  for (let el: Element | null = target; el; el = el.parentElement) {
    const get = registry.get(el);
    if (get) return get().filter((a) => !a.disabled);
  }
  return [];
}

/** Registers `get` on the element in `ref` for as long as the component is mounted. */
export function useContextActions(ref: RefObject<Element | null>, get: () => ContextAction[]): void {
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    return registerContextActions(el, () => get());
  });
}

/**
 * Where an OverflowMenu lends its items: the nearest row or card around it (a table row, a list
 * item, an article card), or any element marked data-context-row.
 */
export const CONTEXT_ROW_SELECTOR = '[data-context-row], tr, li, article';
