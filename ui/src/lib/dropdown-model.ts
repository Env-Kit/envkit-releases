/**
 * Pure parts of the themed picker (`components/ui/Dropdown.tsx`): keyboard moves that skip
 * disabled options, type-ahead the way a native <select> does it, and option groups
 * (the native <optgroup>). Kept out of the component so the renderer suite (no DOM) tests them.
 */

export interface PickerItem {
  label: string;
  disabled?: boolean;
  group?: string;
}

/** The next enabled index from `from` moving by `step` (+1 / -1), or `from` when there is none. */
export function stepEnabled(items: readonly PickerItem[], from: number, step: 1 | -1): number {
  for (let i = from + step; i >= 0 && i < items.length; i += step) {
    if (!items[i]?.disabled) return i;
  }
  return from;
}

/** The first (or, with `last`, the last) enabled index; -1 when every option is disabled. */
export function edgeEnabled(items: readonly PickerItem[], last = false): number {
  const order = items.map((_, i) => i);
  if (last) order.reverse();
  return order.find((i) => !items[i]?.disabled) ?? -1;
}

/**
 * Type-ahead like a native <select>: typed characters build up `buffer` (the caller resets it
 * after a pause). The match is the first enabled option, searching from the one after `active`
 * and wrapping, whose label starts with the buffer (case- and accent-insensitive). A buffer of
 * one repeated letter ("ppp") cycles through the options starting with that letter. Returns -1
 * when nothing matches.
 */
export function typeAheadIndex(items: readonly PickerItem[], buffer: string, active: number): number {
  if (!buffer || !items.length) return -1;
  const fold = (s: string) => s.normalize('NFD').replace(/\p{M}/gu, '').toLocaleLowerCase();
  const typed = fold(buffer);
  const repeated = [...typed].every((c) => c === typed[0]);
  const needle = repeated ? typed[0] ?? '' : typed;
  // A longer, still-matching buffer keeps the current option; a fresh/repeated letter moves on.
  const start = repeated ? active + 1 : active;
  const n = items.length;
  for (let k = 0; k < n; k++) {
    const i = (((start + k) % n) + n) % n;
    const item = items[i];
    if (item && !item.disabled && fold(item.label).startsWith(needle)) return i;
  }
  return -1;
}

/** Consecutive options of the same `group` as one run (the native <optgroup>), in order. */
export function groupRuns<T extends PickerItem>(items: readonly T[]): { group?: string; items: { item: T; index: number }[] }[] {
  const runs: { group?: string; items: { item: T; index: number }[] }[] = [];
  items.forEach((item, index) => {
    const last = runs[runs.length - 1];
    if (last && last.group === item.group) last.items.push({ item, index });
    else runs.push({ group: item.group, items: [{ item, index }] });
  });
  return runs;
}

/**
 * A key that types a character (not a shortcut, not a named key like "Enter"). Space types only
 * inside a word already being typed (`typing`: within the type-ahead pause, as in "php 8.3");
 * otherwise it opens / chooses, like a native select.
 */
export function isTypeAheadKey(
  e: { key: string; ctrlKey: boolean; metaKey: boolean; altKey: boolean },
  typing = false,
): boolean {
  if (e.key.length !== 1 || e.ctrlKey || e.metaKey || e.altKey) return false;
  return e.key !== ' ' || typing;
}
