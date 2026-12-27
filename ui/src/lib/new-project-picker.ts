/**
 * Pure logic behind Sites → New project (the project-type picker dialog;
 * a long dropdown scrolls and is hard to aim at).
 * Grouping, type-to-filter and arrow-key movement live here so they are
 * tested without a DOM; NewProjectPicker.tsx only draws.
 */

export type NewProjectGroup = 'php' | 'rustGo' | 'javascript' | 'other';

/** Display order of the groups (an empty group is not shown). */
export const NEW_PROJECT_GROUPS: readonly NewProjectGroup[] = ['php', 'rustGo', 'javascript', 'other'];

export type NewProjectEntryId =
  | 'laravel'
  | 'laravelRust'
  | 'laravelGo'
  | 'wordpress'
  | 'codeigniter'
  | 'bedrock'
  | 'hyde'
  | 'flarum'
  | 'phpbb'
  | 'blueprint'
  | 'node'
  | 'empty'
  | 'proxy';

/** Which group each project type sits in. */
export const NEW_PROJECT_GROUP_OF: Record<NewProjectEntryId, NewProjectGroup> = {
  laravel: 'php',
  wordpress: 'php',
  codeigniter: 'php',
  bedrock: 'php',
  hyde: 'php',
  flarum: 'php',
  phpbb: 'php',
  laravelRust: 'rustGo',
  laravelGo: 'rustGo',
  node: 'javascript',
  blueprint: 'other',
  empty: 'other',
  proxy: 'other',
};

/**
 * Extra search words per type, in English on purpose: they are tool and
 * framework names a developer types the same in every UI language.
 */
export const NEW_PROJECT_KEYWORDS: Record<NewProjectEntryId, readonly string[]> = {
  laravel: ['php', 'composer', 'artisan'],
  laravelRust: ['rust', 'axum', 'inertia', 'react', 'cargo'],
  laravelGo: ['go', 'golang', 'inertia', 'react'],
  wordpress: ['php', 'wp', 'cms', 'blog'],
  codeigniter: ['php', 'ci4', 'ci'],
  bedrock: ['php', 'wordpress', 'wp', 'roots', 'composer'],
  hyde: ['php', 'hydephp', 'static', 'markdown', 'blade', 'docs', 'blog', 'generator', 'ssg', 'composer'],
  flarum: ['php', 'forum', 'community', 'discussion', 'board', 'composer'],
  phpbb: ['php', 'forum', 'community', 'bulletin', 'board', 'bb'],
  blueprint: ['template', 'zip', 'starter'],
  node: ['javascript', 'js', 'typescript', 'ts', 'next', 'nextjs', 'react', 'vite', 'vue', 'angular', 'express', 'nuxt', 'svelte'],
  empty: ['php', 'blank', 'folder', 'html', 'static'],
  proxy: ['port', 'docker', 'reverse', 'go', 'rust', 'python'],
};

export type PickerEntry = {
  id: NewProjectEntryId;
  label: string;
  desc: string;
};

/** Lowercased, accent-free text for matching (locale-aware lowercase for Arabic/Persian/Turkish dotted i). */
export function normalizeSearch(text: string): string {
  return text
    .normalize('NFKD')
    .replace(/[̀-ͯ]/g, '')
    .toLocaleLowerCase()
    .trim();
}

/**
 * Entries whose label, description, group name or keywords contain every
 * word of the query, in their original order. An empty query keeps all.
 */
export function filterEntries<T extends PickerEntry>(
  entries: readonly T[],
  query: string,
  groupLabel: (group: NewProjectGroup) => string = () => '',
): T[] {
  const words = normalizeSearch(query).split(/\s+/).filter(Boolean);
  if (words.length === 0) return [...entries];
  return entries.filter((e) => {
    const hay = normalizeSearch(
      [e.label, e.desc, groupLabel(NEW_PROJECT_GROUP_OF[e.id]), ...NEW_PROJECT_KEYWORDS[e.id]].join(' '),
    );
    return words.every((w) => hay.includes(w));
  });
}

/** Entries split into the display groups, in group order, empty groups left out; entry order kept. */
export function groupEntries<T extends PickerEntry>(
  entries: readonly T[],
): { group: NewProjectGroup; entries: T[] }[] {
  return NEW_PROJECT_GROUPS.map((group) => ({
    group,
    entries: entries.filter((e) => NEW_PROJECT_GROUP_OF[e.id] === group),
  })).filter((g) => g.entries.length > 0);
}

/** The cards in the order they are drawn (group by group), which Tab, Home/End and Enter use. */
export function displayOrder<T extends PickerEntry>(entries: readonly T[]): T[] {
  return groupEntries(entries).flatMap((g) => g.entries);
}

export type CardRect = { left: number; top: number; width: number; height: number };

export type PickerKey = 'ArrowUp' | 'ArrowDown' | 'ArrowLeft' | 'ArrowRight' | 'Home' | 'End';

/**
 * Where an arrow key moves the focus from card `current`, given every card's
 * box in display order. Purely spatial, so it follows the drawn layout (and an
 * RTL mirror of it) without knowing about columns: a card further in the key's
 * direction wins, preferring one that lines up with the current card (same
 * column for Up/Down, overlapping rows for Left/Right), then the nearest.
 * Home/End go to the first/last card. Returns -1 for "Up with nothing above"
 * (back to the search box), otherwise an index (the same one when there is
 * nowhere to go).
 */
export function nextCardIndex(rects: readonly CardRect[], current: number, key: PickerKey): number {
  const n = rects.length;
  if (n === 0) return -1;
  if (key === 'Home') return 0;
  if (key === 'End') return n - 1;
  if (current < 0 || current >= n) return key === 'ArrowUp' ? -1 : 0;
  const from = rects[current]!;
  const vertical = key === 'ArrowUp' || key === 'ArrowDown';
  const sign = key === 'ArrowDown' || key === 'ArrowRight' ? 1 : -1;
  const center = (r: CardRect) => (vertical ? r.top + r.height / 2 : r.left + r.width / 2);
  const half = (vertical ? from.height : from.width) / 2;
  // Gap between two boxes on the other axis (0 when they overlap there).
  const crossGap = (r: CardRect) =>
    vertical
      ? Math.max(0, r.left - (from.left + from.width), from.left - (r.left + r.width))
      : Math.max(0, r.top - (from.top + from.height), from.top - (r.top + r.height));
  let best = -1;
  let bestScore = Infinity;
  rects.forEach((r, i) => {
    if (i === current) return;
    const main = (center(r) - center(from)) * sign;
    // Only boxes really beyond this one count (half a card, so sub-pixel jitter in one row is ignored).
    if (main < half) return;
    // Lined-up boxes (overlapping on the other axis) always beat the rest; then the nearest,
    // and between equals the one whose middle is closest on the other axis.
    const gap = crossGap(r);
    const crossCenter = vertical ? Math.abs(r.left + r.width / 2 - (from.left + from.width / 2)) : Math.abs(r.top + r.height / 2 - (from.top + from.height / 2));
    const score = (gap > 0 ? 1e6 : 0) + main + gap + crossCenter / 1000;
    if (score < bestScore) {
      best = i;
      bestScore = score;
    }
  });
  if (best === -1) return key === 'ArrowUp' ? -1 : current;
  return best;
}
