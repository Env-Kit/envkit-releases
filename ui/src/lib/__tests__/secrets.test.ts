// The Secrets page's logic (lib/secrets.ts): grouping, search (never a value), choices, the
// export preview per mode, the backup passphrase rule and the clipboard's 30-second clear.
import { describe, expect, it, vi } from 'vitest';
import type { SecretItem } from '@shared/secrets';
import {
  SHARED_PROJECT,
  changeCounts,
  envTone,
  environmentCounts,
  filterSecrets,
  importCount,
  importView,
  looksLikeSecret,
  projectBuckets,
  environmentChoices,
  envOrder,
  exportView,
  groupSecrets,
  isEnvKey,
  matchesSearch,
  passphraseProblem,
  projectChoices,
  projectPickerRows,
  scheduleClipboardClear,
} from '../secrets';

const item = (name: string, project: string, environment: string, type: SecretItem['type'] = 'kv'): SecretItem => ({ id: `${project}-${environment}-${name}`, name, project, environment, type, createdAt: 1, updatedAt: 1 });

describe('secrets page logic', () => {
  it('groups by project, then environment (local, staging, production, then custom), names A–Z', () => {
    const items = [item('B', 'shop', 'production'), item('a', 'shop', 'production'), item('X', 'blog', 'qa'), item('K', 'shop', 'local'), item('Y', 'blog', 'local'), item('Z', 'Api', 'staging')];
    const g = groupSecrets(items);
    expect(g.map((x) => x.project)).toEqual(['Api', 'blog', 'shop']);
    expect(g[1].environments.map((e) => e.environment)).toEqual(['local', 'qa']);
    expect(g[2].environments.map((e) => e.environment)).toEqual(['local', 'production']);
    expect(g[2].environments[1].items.map((i) => i.name)).toEqual(['a', 'B']);
    expect(g[2].count).toBe(3);
    expect(envOrder('production', 'dev')).toBeLessThan(0);
    expect(envOrder('alpha', 'beta')).toBeLessThan(0);
  });

  it('searches names, projects, environments and types only', () => {
    const it1 = item('STRIPE_SECRET', 'shop', 'production', 'token');
    expect(matchesSearch(it1, 'stripe')).toBe(true);
    expect(matchesSearch(it1, 'SHOP')).toBe(true);
    expect(matchesSearch(it1, 'token')).toBe(true);
    expect(matchesSearch(it1, '  ')).toBe(true);
    expect(matchesSearch(it1, 'sk_live')).toBe(false);
    expect(groupSecrets([it1, item('DB', 'blog', 'local')], 'blog').map((g) => g.project)).toEqual(['blog']);
  });

  it('project picker: Shared first, matches by name or domain (prefix first), a new typed name last', () => {
    const projects = ['admin-shop', 'blog', 'shop'];
    const hostOf = (p: string) => (p === 'blog' ? 'news.test' : `${p}.test`);
    const rows = (q: string, showAll = false) => projectPickerRows(projects, q, { sharedLabel: 'Shared', hostOf, showAll }).map((r) => `${r.kind}:${r.value}`);
    expect(rows('')).toEqual(['shared:', 'project:admin-shop', 'project:blog', 'project:shop']);
    expect(rows('shop')).toEqual(['project:shop', 'project:admin-shop']);
    expect(rows('news')).toEqual(['project:blog', 'custom:news']);
    expect(rows('sha')).toEqual(['shared:', 'custom:sha']);
    expect(rows('  billing ')).toEqual(['custom:billing']);
    // Opened on a saved value: the whole list, no "use" row.
    expect(rows('blog', true)).toEqual(['shared:', 'project:admin-shop', 'project:blog', 'project:shop']);
  });

  it('offers the sites and the projects already used, and the custom environments after the built-in three', () => {
    expect(projectChoices(['shop', 'blog'], [item('A', 'shop', 'local'), item('B', 'internal', 'local')])).toEqual(['blog', 'internal', 'shop']);
    expect(environmentChoices([item('A', 'p', 'qa'), item('B', 'p', 'local'), item('C', 'p', 'demo')])).toEqual(['local', 'staging', 'production', 'demo', 'qa']);
  });

  it('knows which names a .env file can hold', () => {
    for (const ok of ['APP_KEY', '_X', 'a.b-c', 'K1']) expect(isEnvKey(ok)).toBe(true);
    for (const bad of ['1KEY', 'my key', '', 'KEY=', 'ÄPI']) expect(isEnvKey(bad)).toBe(false);
  });

  it('shows the file-only keys as kept (merge) or removed (replace)', () => {
    const changes = [
      { name: 'A', change: 'add' as const },
      { name: 'B', change: 'keep' as const },
      { name: 'C', change: 'same' as const },
    ];
    expect(exportView(changes, 'merge').map((c) => c.change)).toEqual(['add', 'keep', 'same']);
    const replace = exportView(changes, 'replace');
    expect(replace.map((c) => c.change)).toEqual(['add', 'remove', 'same']);
    expect(changeCounts(replace)).toEqual({ add: 1, change: 0, same: 1, keep: 0, remove: 1 });
  });

  it('asks for a backup passphrase of 10+ characters, typed twice', () => {
    expect(passphraseProblem('short', 'short')).toBe('short');
    expect(passphraseProblem('long enough!', 'long enough?')).toBe('mismatch');
    expect(passphraseProblem('long enough!', 'long enough!')).toBeNull();
    // Characters, not UTF-16 units.
    expect(passphraseProblem('🔑🔑🔑🔑🔑🔑🔑🔑🔑', '🔑🔑🔑🔑🔑🔑🔑🔑🔑')).toBe('short');
  });

  it('clears the clipboard after 30 s unless something else was copied, and can be cancelled', async () => {
    vi.useFakeTimers();
    try {
      let board = 'secret-value';
      const clip = { writeText: vi.fn(async (t: string) => void (board = t)), readText: vi.fn(async () => board) };
      scheduleClipboardClear('secret-value', clip);
      await vi.advanceTimersByTimeAsync(29_999);
      expect(board).toBe('secret-value');
      await vi.advanceTimersByTimeAsync(1);
      expect(board).toBe('');

      board = 'secret-value';
      scheduleClipboardClear('secret-value', clip);
      board = 'something the user copied';
      await vi.advanceTimersByTimeAsync(30_000);
      expect(board).toBe('something the user copied');

      board = 'secret-value';
      const cancel = scheduleClipboardClear('secret-value', clip);
      cancel();
      await vi.advanceTimersByTimeAsync(30_000);
      expect(board).toBe('secret-value');

      // A clipboard that can't be read is cleared anyway.
      const blind = { writeText: vi.fn(async () => {}) };
      scheduleClipboardClear('v', blind);
      await vi.advanceTimersByTimeAsync(30_000);
      expect(blind.writeText).toHaveBeenCalledWith('');
    } finally {
      vi.useRealTimers();
    }
  });

  it('calls the browser timers unbound (WebView2/WebKit throw "Illegal invocation" on a foreign `this`)', async () => {
    vi.useFakeTimers();
    const fakeSet = globalThis.setTimeout;
    const fakeClear = globalThis.clearTimeout;
    // The real browser setTimeout/clearTimeout brand-check `this` (window or undefined only).
    const guard = <F extends (...a: never[]) => unknown>(f: F) =>
      function (this: unknown, ...args: Parameters<F>) {
        if (this !== undefined && this !== globalThis) throw new TypeError('Illegal invocation');
        return f(...args);
      };
    globalThis.setTimeout = guard(fakeSet) as unknown as typeof setTimeout;
    globalThis.clearTimeout = guard(fakeClear) as unknown as typeof clearTimeout;
    try {
      let board = 'secret-value';
      const clip = { writeText: vi.fn(async (t: string) => void (board = t)), readText: vi.fn(async () => board) };
      const cancel = scheduleClipboardClear('secret-value', clip);
      expect(typeof cancel).toBe('function');
      await vi.advanceTimersByTimeAsync(30_000);
      expect(board).toBe('');
      scheduleClipboardClear('other', clip)();
    } finally {
      globalThis.setTimeout = fakeSet;
      globalThis.clearTimeout = fakeClear;
      vi.useRealTimers();
    }
  });
});

describe('secrets page: projects, environments, search, import filter', () => {
  const items = [item('APP_KEY', 'shop', 'local'), item('DB_PASSWORD', 'shop', 'production'), item('STRIPE_SECRET', 'shop', 'production', 'token'), item('SENTRY_TOKEN', SHARED_PROJECT, 'local'), item('X', 'blog', 'qa')];

  it('lists projects A–Z with counts and Shared last (always there)', () => {
    expect(projectBuckets(items)).toEqual([
      { project: 'blog', count: 1 },
      { project: 'shop', count: 3 },
      { project: SHARED_PROJECT, count: 1 },
    ]);
    expect(projectBuckets([])).toEqual([{ project: SHARED_PROJECT, count: 0 }]);
  });

  it('counts environments per project: the built-in three always, then custom ones', () => {
    expect(environmentCounts(items, 'shop')).toEqual([
      { environment: 'local', count: 1 },
      { environment: 'staging', count: 0 },
      { environment: 'production', count: 2 },
    ]);
    expect(environmentCounts(items).map((e) => e.environment)).toEqual(['local', 'staging', 'production', 'qa']);
    expect(environmentCounts(items, SHARED_PROJECT)[0]).toEqual({ environment: 'local', count: 1 });
  });

  it('filters by project (Shared included), environment and the search', () => {
    expect(filterSecrets(items, { project: 'shop', environment: 'production' }).map((i) => i.name)).toEqual(['DB_PASSWORD', 'STRIPE_SECRET']);
    expect(filterSecrets(items, { project: 'shop', environment: null, query: 'stripe' }).map((i) => i.name)).toEqual(['STRIPE_SECRET']);
    expect(filterSecrets(items, { project: SHARED_PROJECT }).map((i) => i.name)).toEqual(['SENTRY_TOKEN']);
    expect(filterSecrets(items, { query: 'qa' }).map((i) => i.name)).toEqual(['X']);
  });

  it('colours environments: local mint, staging amber, production red, custom neutral', () => {
    expect(['local', 'staging', 'production', 'qa'].map(envTone)).toEqual(['primary', 'warning', 'danger', 'neutral']);
  });

  it('marks the keys that do not look like secrets as skipped, listed last, and counts what an import saves', () => {
    expect(['APP_KEY', 'db_password', 'GITHUB_TOKEN', 'STRIPE_SECRET', 'MAIL_PWD'].every(looksLikeSecret)).toBe(true);
    expect(['APP_NAME', 'DB_HOST', 'APP_DEBUG'].some(looksLikeSecret)).toBe(false);
    const entries = [
      { name: 'APP_NAME', status: 'new' as const },
      { name: 'APP_KEY', status: 'changed' as const },
      { name: 'DB_PASSWORD', status: 'new' as const },
      { name: 'MAIL_PASSWORD', status: 'same' as const },
    ];
    const on = importView(entries, true);
    expect(on).toEqual([
      { name: 'APP_KEY', status: 'changed' },
      { name: 'DB_PASSWORD', status: 'new' },
      { name: 'MAIL_PASSWORD', status: 'same' },
      { name: 'APP_NAME', status: 'skipped' },
    ]);
    expect(importCount(on, true)).toBe(2);
    expect(importCount(on, false)).toBe(1);
    const off = importView(entries, false);
    expect(off.map((e) => e.status)).toEqual(['new', 'changed', 'new', 'same']);
    expect(importCount(off, true)).toBe(3);
  });
});
