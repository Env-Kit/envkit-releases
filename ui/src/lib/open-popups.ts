import { useLayoutEffect } from 'react';

/**
 * The lists and menus open right now (Dropdown, Combobox, the ⋯ and right-click menus, filters).
 * A dialog asks before it closes on a backdrop click: a click outside belongs to the list first,
 * so it closes only the list and the dialog behind it stays (use-backdrop-dismiss.ts).
 */
const open = new Set<symbol>();

/** Counts one open popup until the returned function is called. */
export function trackPopup(): () => void {
  const id = Symbol('popup');
  open.add(id);
  return () => {
    open.delete(id);
  };
}

export function isPopupOpen(): boolean {
  return open.size > 0;
}

/** Every popup that closes on an outside click calls this with its open state. */
export function useOpenPopup(isOpen: boolean): void {
  useLayoutEffect(() => (isOpen ? trackPopup() : undefined), [isOpen]);
}
