/** Pure parts of the free-typing picker (`components/ui/Combobox.tsx`), tested without a DOM. */

export interface Suggestion {
  value: string;
  /** Shown instead of the value when they differ. */
  label?: string;
  /** Secondary line (a user's id, a host). */
  hint?: string;
}

const fold = (s: string) =>
  s
    .normalize('NFD')
    .replace(/\p{M}/gu, '')
    .toLocaleLowerCase()
    .trim();

/**
 * The suggestions for what is typed: those that start with it, then those that contain it, each in
 * their own order. Nothing typed: all of them. When the text is already exactly one suggestion and
 * nothing else matches there is nothing left to suggest.
 */
export function filterSuggestions<T extends Suggestion>(options: readonly T[], typed: string): T[] {
  const q = fold(typed);
  if (!q) return [...options];
  const starts: T[] = [];
  const contains: T[] = [];
  for (const o of options) {
    const texts = [fold(o.value), ...(o.label ? [fold(o.label)] : [])];
    if (texts.some((x) => x.startsWith(q)) || (o.hint && fold(o.hint) === q)) starts.push(o);
    else if (texts.some((x) => x.includes(q))) contains.push(o);
  }
  const hits = [...starts, ...contains];
  return hits.length === 1 && hits[0].value === typed ? [] : hits;
}

/**
 * Where an arrow key lands: from nothing highlighted (-1) Down starts at the first row and Up at
 * the last; past either end it wraps.
 */
export function stepSuggestion(count: number, active: number, step: 1 | -1): number {
  if (count === 0) return -1;
  if (active < 0) return step > 0 ? 0 : count - 1;
  return (active + step + count) % count;
}
