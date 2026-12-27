import type { RedisKeyDetails, RedisWritableType, RedisWriteValue } from '@shared/ipc';

/** A folder (shared `:` prefix) or a key in the Redis key tree. */
export interface KeyTreeNode {
  /** Folder: the prefix segment. Key: the full key name. */
  label: string;
  /** Folder: `user:42:` (unique id). Key: the key itself. */
  id: string;
  /** Present for a key. */
  key?: string;
  /** Folders only: nested folders first, then keys, both sorted. */
  children?: KeyTreeNode[];
  /** Folders only: number of keys below. */
  count?: number;
}

interface Folder {
  folders: Map<string, Folder>;
  keys: string[];
}

/**
 * Group keys into a tree by `:` (always on, no toggle). A key sits in the folder
 * of every segment but its last, and is shown by its full name.
 */
export function buildKeyTree(keys: readonly string[]): KeyTreeNode[] {
  const root: Folder = { folders: new Map(), keys: [] };
  for (const key of keys) {
    const parts = key.split(':');
    let node = root;
    for (const part of parts.slice(0, -1)) {
      let next = node.folders.get(part);
      if (!next) {
        next = { folders: new Map(), keys: [] };
        node.folders.set(part, next);
      }
      node = next;
    }
    node.keys.push(key);
  }
  const collator = new Intl.Collator(undefined, { numeric: true });
  const toNodes = (folder: Folder, prefix: string): KeyTreeNode[] => {
    const folders = [...folder.folders.entries()]
      .sort(([a], [b]) => collator.compare(a, b))
      .map(([name, sub]): KeyTreeNode => {
        const id = `${prefix}${name}:`;
        const children = toNodes(sub, id);
        return { label: name, id, children, count: countKeys(children) };
      });
    const leaves = [...folder.keys].sort(collator.compare).map((k): KeyTreeNode => ({ label: k, id: k, key: k }));
    return [...folders, ...leaves];
  };
  return toNodes(root, '');
}

function countKeys(nodes: KeyTreeNode[]): number {
  return nodes.reduce((n, node) => n + (node.key !== undefined ? 1 : (node.count ?? 0)), 0);
}

/** "4 min", "2 h", "3 days" in the UI language (Intl unit formatting). */
export function formatDuration(seconds: number, lang: string): string {
  const units: [Intl.NumberFormatOptions['unit'], number][] = [
    ['day', 86_400],
    ['hour', 3_600],
    ['minute', 60],
    ['second', 1],
  ];
  const [unit, size] = units.find(([, s]) => seconds >= s) ?? units[units.length - 1]!;
  const value = Math.floor(seconds / size);
  try {
    return new Intl.NumberFormat(lang, { style: 'unit', unit, unitDisplay: 'short' }).format(value);
  } catch {
    return `${value} ${unit}`;
  }
}

/** Whole-percent hit ratio, or null before the server has served a lookup. */
export function formatHitRatio(ratio: number | null, lang: string): string | null {
  if (ratio === null) return null;
  return new Intl.NumberFormat(lang, { style: 'percent', maximumFractionDigits: 0 }).format(ratio);
}

/** A string value pretty-printed when it is a JSON object/array, else null. */
export function prettyJson(text: string): string | null {
  const t = text.trim();
  if (!(t.startsWith('{') || t.startsWith('['))) return null;
  try {
    return JSON.stringify(JSON.parse(t), null, 2);
  } catch {
    return null;
  }
}

/**
 * True when a value holds bytes that aren't text (a serialised object, an image). They arrive
 * as U+FFFD, so saving would destroy them: such a value is shown, never written back.
 */
export function hasBinary(details: RedisKeyDetails): boolean {
  return details.binary === true || JSON.stringify(details.value).includes('\uFFFD');
}

/** The text a key's value is edited as: raw for strings, JSON for collections. */
export function toEditText(details: RedisKeyDetails): string {
  switch (details.type) {
    case 'string':
      return details.value;
    case 'hash':
      return JSON.stringify(Object.fromEntries(details.value), null, 2);
    case 'list':
    case 'set':
      return JSON.stringify(details.value, null, 2);
    case 'zset':
      return JSON.stringify(Object.fromEntries(details.value.map(([m, s]) => [m, Number(s)])), null, 2);
    case 'stream':
      return '';
  }
}

/** Placeholder for a new value of each type. */
export const VALUE_PLACEHOLDER: Record<RedisWritableType, string> = {
  string: 'hello',
  hash: '{ "field": "value" }',
  list: '["first", "second"]',
  set: '["a", "b"]',
  zset: '{ "member": 1 }',
};

/** What went wrong with typed value text (the UI localizes it). */
export type EditTextError = 'json' | 'shape' | 'empty';

/** Parse edited text back into a write; strings are taken as-is. */
export function parseEditText(
  type: RedisWritableType,
  text: string,
): { ok: true; value: RedisWriteValue } | { ok: false; error: EditTextError } {
  if (type === 'string') return { ok: true, value: { type, value: text } };
  let data: unknown;
  try {
    data = JSON.parse(text);
  } catch {
    return { ok: false, error: 'json' };
  }
  const scalar = (v: unknown) => typeof v === 'string' || typeof v === 'number' || typeof v === 'boolean';
  if (type === 'list' || type === 'set') {
    if (!Array.isArray(data) || !data.every(scalar)) return { ok: false, error: 'shape' };
    if (data.length === 0) return { ok: false, error: 'empty' };
    return { ok: true, value: { type, value: data.map(String) } };
  }
  if (!data || typeof data !== 'object' || Array.isArray(data)) return { ok: false, error: 'shape' };
  const entries = Object.entries(data as Record<string, unknown>);
  if (entries.length === 0) return { ok: false, error: 'empty' };
  if (type === 'hash') {
    if (!entries.every(([, v]) => scalar(v))) return { ok: false, error: 'shape' };
    return { ok: true, value: { type, value: entries.map(([k, v]) => [k, String(v)]) } };
  }
  if (!entries.every(([, v]) => typeof v === 'number' && Number.isFinite(v))) return { ok: false, error: 'shape' };
  return { ok: true, value: { type, value: entries.map(([m, s]) => [m, s as number]) } };
}
