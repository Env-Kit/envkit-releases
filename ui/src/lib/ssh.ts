/**
 * Servers → SSH: the page's pure rules (quick connect, grouping, the SFTP panel's folder
 * following, paths, sizes) and the open-tabs store, which lives outside React so tabs stay put
 * when the user leaves the page and comes back. The tabs themselves live in envkitd (they
 * survive a window reload); this store only remembers which one is in front.
 */
import { useSyncExternalStore } from 'react';
import type { SftpEntry, SshAuthKind, SshSession, SshTabView } from '@shared/ssh';
import { sourceFields } from '@/lib/server-sources';

// ── quick connect ─────────────────────────────────────────────────────────────

export interface QuickTarget {
  user: string;
  host: string;
  port: number;
}

/**
 * `user@host[:port]`, `host`, `host:port`, `[v6]:port`; the user defaults to root (on
 * purpose: servers are mostly reached as root). Null for anything else.
 */
export function parseQuickConnect(raw: string): QuickTarget | null {
  let s = raw.trim();
  if (!s || /\s/.test(s)) return null;
  if (s.startsWith('ssh://')) s = s.slice(6);
  let user = 'root';
  const at = s.lastIndexOf('@');
  if (at >= 0) {
    user = s.slice(0, at);
    s = s.slice(at + 1);
    if (!/^[A-Za-z0-9._$-]+$/.test(user) || user.startsWith('-')) return null;
  }
  let host = s;
  let port = 22;
  const v6 = /^\[([0-9a-fA-F:.]+)\](?::(\d+))?$/.exec(s);
  if (v6) {
    host = v6[1];
    if (v6[2]) port = Number(v6[2]);
  } else {
    const m = /^([^:]+)(?::(\d+))?$/.exec(s);
    if (!m) return null;
    host = m[1];
    if (m[2]) port = Number(m[2]);
  }
  if (!host || host.startsWith('-') || !/^[A-Za-z0-9.:-]+$/.test(host)) return null;
  if (!Number.isInteger(port) || port < 1 || port > 65535) return null;
  return { user, host, port };
}

export function targetLabel(t: { user: string; host: string; port: number }): string {
  const host = t.host.includes(':') ? `[${t.host}]` : t.host;
  return `${t.user}@${host}:${t.port}`;
}

// ── the sessions list ─────────────────────────────────────────────────────────

/** `source`: the ready servers of one source (server-sources.ts); `view`: a list of its own instead of sessions. */
export type SessionFilter = { kind: 'all' } | { kind: 'favorites' } | { kind: 'group'; group: string } | { kind: 'env'; env: string } | { kind: 'source'; id: string } | { kind: 'view'; id: string };

/** `envName`: the session's environment tag name, so "production" finds the tagged ones. */
export function matchesSearch(s: { name: string; host: string; user: string; group?: string }, q: string, envName?: string): boolean {
  const n = q.trim().toLowerCase();
  if (!n) return true;
  return [s.name, s.host, s.user, s.group ?? '', `${s.user}@${s.host}`, envName ?? ''].some((x) => x.toLowerCase().includes(n));
}

export interface SessionGroup {
  /** null: sessions without a group. */
  group: string | null;
  sessions: SshSession[];
}

const byName = (a: SshSession, b: SshSession) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base' });

/**
 * The order a group's sessions show in (envkit-core ssh/store.rs `display_cmp`): the ones placed by
 * a drag by their place, then the rest favourites first and by name (the order before drag-and-drop).
 */
export function compareSessions(a: SshSession, b: SshSession): number {
  if (a.order != null && b.order != null) return a.order - b.order || byName(a, b);
  if (a.order != null) return -1;
  if (b.order != null) return 1;
  return Number(b.favorite) - Number(a.favorite) || byName(a, b);
}

/**
 * Whether the list can be reordered by hand: only when it shows whole groups (All sessions, or one
 * group) with no search. Favourites, an environment or a search hide sessions, so a place between
 * two rows there would be a guess; those views don't drag (Move to group… still works).
 */
export function canReorder(filter: SessionFilter, q: string): boolean {
  return q.trim() === '' && (filter.kind === 'all' || filter.kind === 'group');
}

/** Where moved sessions go: a group (null = ungrouped) and the session they land before (null = the end). */
export interface MovePlan {
  group: string | null;
  beforeId: string | null;
}

/** What the pointer is over while dragging: a row (its upper or lower half) or a group (list header or the Groups rail). */
export type DropTarget = { kind: 'row'; id: string; after: boolean } | { kind: 'group'; group: string | null };

const groupOf = (groups: SessionGroup[], id: string) => groups.find((g) => g.sessions.some((s) => s.id === id));

/** The drop of `ids` on `target` as a move, or null when nothing would change (or the target is one of them). */
export function dropPlan(groups: SessionGroup[], ids: string[], target: DropTarget): MovePlan | null {
  if (ids.length === 0) return null;
  let plan: MovePlan;
  if (target.kind === 'group') {
    plan = { group: target.group, beforeId: null };
  } else {
    if (ids.includes(target.id)) return null;
    const g = groupOf(groups, target.id);
    if (!g) return null;
    const i = g.sessions.findIndex((s) => s.id === target.id);
    // After a row: before the next one that isn't being moved.
    const next = target.after ? g.sessions.slice(i + 1).find((s) => !ids.includes(s.id)) : g.sessions[i];
    plan = { group: g.group, beforeId: next?.id ?? null };
  }
  // One session dropped where it already is: nothing to do.
  if (ids.length === 1) {
    const from = groupOf(groups, ids[0]);
    if (from && from.group === plan.group) {
      const i = from.sessions.findIndex((s) => s.id === ids[0]);
      const after = from.sessions[i + 1]?.id ?? null;
      if (plan.beforeId === after) return null;
    }
  }
  return plan;
}

/** Alt+↑ / Alt+↓ on a row: one place up or down in its group (null at the group's edge). */
export function keyboardMovePlan(groups: SessionGroup[], id: string, dir: 'up' | 'down'): MovePlan | null {
  const g = groupOf(groups, id);
  if (!g) return null;
  const i = g.sessions.findIndex((s) => s.id === id);
  if (dir === 'up') return i > 0 ? { group: g.group, beforeId: g.sessions[i - 1].id } : null;
  if (i >= g.sessions.length - 1) return null;
  return { group: g.group, beforeId: g.sessions[i + 2]?.id ?? null };
}

/** The target group's ids in the order the list draws them (sent with a move, so the server numbers exactly what was seen). */
export function shownIds(all: SshSession[], group: string | null): string[] {
  return all
    .filter((s) => (s.group?.trim() || null) === group)
    .sort(compareSessions)
    .map((s) => s.id);
}

/** Saved sessions grouped for the list: named groups A–Z, then the ungrouped ones; in each, the dragged order, else favorites first. */
export function groupSessions(all: SshSession[], filter: SessionFilter, q: string, envName: (s: SshSession) => string | undefined = () => undefined): SessionGroup[] {
  const shown = all
    .filter((s) => matchesSearch(s, q, envName(s)))
    .filter((s) => (filter.kind === 'favorites' ? s.favorite : filter.kind === 'group' ? s.group === filter.group : filter.kind === 'env' ? s.env === filter.env : filter.kind === 'all'));
  const by = new Map<string | null, SshSession[]>();
  for (const s of shown) {
    const g = s.group?.trim() || null;
    by.set(g, [...(by.get(g) ?? []), s]);
  }
  const order = compareSessions;
  const named = [...by.keys()].filter((g): g is string => g !== null).sort((a, b) => a.localeCompare(b, undefined, { sensitivity: 'base' }));
  const out: SessionGroup[] = named.map((g) => ({ group: g, sessions: (by.get(g) ?? []).sort(order) }));
  const loose = by.get(null);
  if (loose?.length) out.push({ group: null, sessions: loose.sort(order) });
  return out;
}

/** The sessions most recently connected (at most `n`). */
export function recentSessions(all: SshSession[], n = 5): SshSession[] {
  return all
    .filter((s) => typeof s.lastConnected === 'number')
    .sort((a, b) => (b.lastConnected ?? 0) - (a.lastConnected ?? 0))
    .slice(0, n);
}

// ── jump hosts ────────────────────────────────────────────────────────────────

/** The most jump hosts in front of a server (envkit-core ssh/store.rs MAX_JUMPS). */
export const MAX_JUMPS = 4;

type Jumpable = { id: string; jumpId?: string };

/**
 * The jump hosts session `id` connects through, outermost first ([] without one). Null when one
 * of them is gone, they loop, or there are more than MAX_JUMPS.
 */
export function jumpChain<T extends Jumpable>(all: T[], id: string): T[] | null {
  const byId = new Map(all.map((s) => [s.id, s]));
  const out: T[] = [];
  let next = byId.get(id)?.jumpId;
  while (next) {
    if (next === id || out.some((s) => s.id === next) || out.length >= MAX_JUMPS) return null;
    const s = byId.get(next);
    if (!s) return null;
    out.unshift(s);
    next = s.jumpId;
  }
  return out;
}

/**
 * The sessions the editor offers as the jump host of `selfId` (empty: a new session): not itself,
 * none that connects through it (a loop), none whose own chain is broken or already as long as allowed.
 */
export function jumpCandidates<T extends Jumpable>(all: T[], selfId: string): T[] {
  return all.filter((s) => {
    if (selfId && s.id === selfId) return false;
    const chain = jumpChain(all, s.id);
    if (!chain || chain.length >= MAX_JUMPS) return false;
    return !selfId || !chain.some((c) => c.id === selfId);
  });
}

export const AUTH_ICON: Record<SshAuthKind, 'lock' | 'paperclip' | 'clipboard' | 'shield'> = { envkit: 'lock', keyFile: 'paperclip', password: 'clipboard', agent: 'shield' };

/** "Now", "12 min ago"… as i18n parts: [key, count]. */
export function agoParts(unixSeconds: number | undefined, nowMs: number): [string, number] | null {
  if (typeof unixSeconds !== 'number') return null;
  const s = Math.max(0, Math.round(nowMs / 1000 - unixSeconds));
  if (s < 60) return ['ssh.ago.now', 0];
  if (s < 3600) return ['ssh.ago.min', Math.floor(s / 60)];
  if (s < 86400) return ['ssh.ago.hour', Math.floor(s / 3600)];
  return ['ssh.ago.day', Math.floor(s / 86400)];
}

// ── the SFTP panel ────────────────────────────────────────────────────────────

/**
 * The panel follows the terminal's folder while `following` is on. Browsing by hand pauses it;
 * the chip (or "Go to terminal folder") turns it back on and jumps there.
 */
export interface FollowState {
  following: boolean;
  /** The folder listed (or being listed). */
  path: string | null;
}

export type FollowAction = { type: 'cwd'; cwd: string | null } | { type: 'browse'; path: string } | { type: 'follow'; cwd: string | null } | { type: 'pause' };

export function followReducer(s: FollowState, a: FollowAction): FollowState {
  switch (a.type) {
    case 'cwd':
      return s.following && a.cwd && a.cwd !== s.path ? { ...s, path: a.cwd } : s;
    case 'browse':
      return a.path === s.path && !s.following ? s : { following: false, path: a.path };
    case 'follow':
      return { following: true, path: a.cwd ?? s.path };
    case 'pause':
      return s.following ? { ...s, following: false } : s;
  }
}

/** `/srv/envkit/shop` → [{name:'/', path:'/'}, {name:'srv', path:'/srv'}, …]. */
export function breadcrumbs(path: string): { name: string; path: string }[] {
  const parts = path.split('/').filter(Boolean);
  const out = [{ name: '/', path: '/' }];
  let acc = '';
  for (const p of parts) {
    acc += `/${p}`;
    out.push({ name: p, path: acc });
  }
  return out;
}

export function joinPath(dir: string, name: string): string {
  if (name.startsWith('/')) return name;
  return `${dir.replace(/\/+$/, '')}/${name}`.replace(/^\/\//, '/') || '/';
}

export function parentPath(path: string): string | null {
  const n = path.replace(/\/+$/, '');
  if (!n || n === '/') return null;
  const i = n.lastIndexOf('/');
  return i <= 0 ? '/' : n.slice(0, i);
}

/** Folders first, then by name (dotfiles hidden unless asked). */
export function sortEntries(entries: SftpEntry[], showHidden: boolean): SftpEntry[] {
  const isDir = (e: SftpEntry) => e.kind === 'dir' || (e.kind === 'link' && e.targetDir === true);
  return entries
    .filter((e) => showHidden || !e.name.startsWith('.'))
    .slice()
    .sort((a, b) => Number(isDir(b)) - Number(isDir(a)) || a.name.localeCompare(b.name, undefined, { sensitivity: 'base', numeric: true }));
}

export function entryIsDir(e: SftpEntry): boolean {
  return e.kind === 'dir' || (e.kind === 'link' && e.targetDir === true);
}

/** What a file is, for its icon in the SFTP list. */
export type FileKind = 'dir' | 'link' | 'code' | 'script' | 'config' | 'secret' | 'image' | 'media' | 'archive' | 'text' | 'file';

const EXT_KIND: Record<string, FileKind> = {};
const kinds: [FileKind, string][] = [
  ['code', 'php js mjs cjs ts tsx jsx vue svelte py rb go rs java kt c h cpp hpp cs swift html htm css scss sass less twig blade sql graphql'],
  ['script', 'sh bash zsh fish ps1 bat cmd'],
  ['config', 'json yml yaml toml ini conf cnf xml lock neon properties service timer env-example editorconfig'],
  ['secret', 'pem key crt cer p12 pfx pub gpg asc'],
  ['image', 'png jpg jpeg gif webp avif svg ico bmp tiff'],
  ['media', 'mp4 mov webm mkv avi mp3 wav ogg flac m4a'],
  ['archive', 'zip tar gz tgz bz2 xz zst 7z rar deb rpm jar phar'],
  ['text', 'txt md markdown rst log csv tsv pdf'],
];
for (const [k, list] of kinds) for (const e of list.split(' ')) EXT_KIND[e] = k;
const NAME_KIND: Record<string, FileKind> = {
  '.env': 'secret', '.htpasswd': 'secret', authorized_keys: 'secret', known_hosts: 'secret', id_rsa: 'secret', id_ed25519: 'secret',
  '.gitignore': 'config', '.gitattributes': 'config', '.htaccess': 'config', '.editorconfig': 'config', '.npmrc': 'config', '.nvmrc': 'config',
  dockerfile: 'config', makefile: 'script', procfile: 'config', artisan: 'script', 'composer.lock': 'config', 'package-lock.json': 'config',
  readme: 'text', license: 'text', changelog: 'text',
};

export function fileKind(e: Pick<SftpEntry, 'name' | 'kind'> & { targetDir?: boolean | null }): FileKind {
  if (e.kind === 'dir') return 'dir';
  if (e.kind === 'link') return 'link';
  const name = e.name.toLowerCase();
  if (NAME_KIND[name]) return NAME_KIND[name];
  if (name.startsWith('.env')) return 'secret';
  const dot = name.lastIndexOf('.');
  const ext = dot > 0 ? name.slice(dot + 1) : dot === 0 ? '' : '';
  return EXT_KIND[ext] ?? (dot === 0 ? 'config' : 'file');
}

/** `rwxr-xr-x` of a mode's lower bits. */
export function permString(mode: number | null | undefined): string {
  if (typeof mode !== 'number') return '';
  const bits = 'rwxrwxrwx';
  let s = '';
  for (let i = 0; i < 9; i++) s += mode & (1 << (8 - i)) ? bits[i] : '-';
  return s;
}

export function formatSize(n: number): string {
  if (!Number.isFinite(n) || n < 0) return '';
  if (n < 1024) return `${n} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let v = n / 1024;
  let u = 0;
  while (v >= 1024 && u < units.length - 1) {
    v /= 1024;
    u++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[u]}`;
}

/** Seconds left of a transfer, or null when unknown. */
export function etaSeconds(size: number, done: number, speed: number): number | null {
  if (!(speed > 0) || !(size > done)) return null;
  return Math.ceil((size - done) / speed);
}

// ── open tabs ─────────────────────────────────────────────────────────────────

interface TabsSnapshot {
  tabs: SshTabView[];
  /** null: the Sessions home is in front. */
  active: string | null;
  /** Names the user gave tabs (Rename on the tab's menu): the layout doc's, kept in envkitd (lib/ssh-layout-store.ts). */
  titles: Record<string, string>;
  /** Tabs whose files panel is hidden (Ctrl+B, or the tab's menu). */
  noPanel: Record<string, true>;
}

let snapshot: TabsSnapshot = { tabs: [], active: null, titles: {}, noPanel: {} };
const listeners = new Set<() => void>();

function set(next: TabsSnapshot): void {
  snapshot = next;
  for (const l of listeners) l();
}

export const sshTabs = {
  get: () => snapshot,
  subscribe(l: () => void): () => void {
    listeners.add(l);
    return () => listeners.delete(l);
  },
  /** The daemon's list (after a reload, or a poll); the front tab stays if it still exists. */
  replace(tabs: SshTabView[]): void {
    const active = snapshot.active && tabs.some((t) => t.tab === snapshot.active) ? snapshot.active : null;
    set({ ...snapshot, tabs, active });
  },
  upsert(tab: SshTabView, front = false): void {
    const tabs = snapshot.tabs.some((t) => t.tab === tab.tab) ? snapshot.tabs.map((t) => (t.tab === tab.tab ? { ...t, ...tab } : t)) : [...snapshot.tabs, tab];
    set({ ...snapshot, tabs, active: front ? tab.tab : snapshot.active });
  },
  patch(id: string, p: Partial<SshTabView>): void {
    if (!snapshot.tabs.some((t) => t.tab === id)) return;
    set({ ...snapshot, tabs: snapshot.tabs.map((t) => (t.tab === id ? { ...t, ...p } : t)) });
  },
  remove(id: string): void {
    const i = snapshot.tabs.findIndex((t) => t.tab === id);
    if (i < 0) return;
    const tabs = snapshot.tabs.filter((t) => t.tab !== id);
    const active = snapshot.active === id ? (tabs[Math.min(i, tabs.length - 1)]?.tab ?? null) : snapshot.active;
    set({ ...snapshot, tabs, active });
  },
  /** The layout doc's tab names (renameTab in lib/ssh-layout-store.ts changes them). */
  setTitles(titles: Record<string, string>): void {
    if (titles !== snapshot.titles) set({ ...snapshot, titles });
  },
  togglePanel(id: string): void {
    const noPanel = { ...snapshot.noPanel };
    if (noPanel[id]) delete noPanel[id];
    else noPanel[id] = true;
    set({ ...snapshot, noPanel });
  },
  front(id: string | null): void {
    if (snapshot.active !== id) set({ ...snapshot, active: id });
  },
  /** Shows or hides a tab's files panel (as it was in the window it came from). */
  setPanel(id: string, shown: boolean): void {
    if (!snapshot.noPanel[id] === shown) return;
    const noPanel = { ...snapshot.noPanel };
    if (shown) delete noPanel[id];
    else noPanel[id] = true;
    set({ ...snapshot, noPanel });
  },
};

export function useSshTabs(): TabsSnapshot {
  return useSyncExternalStore(sshTabs.subscribe, sshTabs.get, sshTabs.get);
}

/** What a tab is called in the strip: the user's name for it, else the session's. */
export function tabTitle(snap: Pick<TabsSnapshot, 'titles'>, tab: Pick<SshTabView, 'tab' | 'name'>): string {
  return snap.titles[tab.tab] ?? tab.name;
}

/** The tabs a "close others" / "close to the right" closes. */
export function tabsToClose(order: string[], id: string, which: 'others' | 'right'): string[] {
  const i = order.indexOf(id);
  if (i < 0) return [];
  return which === 'others' ? order.filter((x) => x !== id) : order.slice(i + 1);
}

/** A placeholder view for a tab just opened (the daemon's view replaces it). */
export function pendingTab(tab: string, t: { name: string; host: string; port: number; user: string; auth: SshAuthKind; sessionId?: string | null }): SshTabView {
  return { tab, sessionId: t.sessionId ?? null, name: t.name, host: t.host, port: t.port, user: t.user, auth: t.auth, ...sourceFields(t), follow: true, integration: true, state: { phase: 'connecting' }, cwd: null, hostKey: null, cols: 0, rows: 0, home: null };
}

/** The state dot's colour class for a tab. */
export function phaseTone(phase: string): 'ok' | 'busy' | 'bad' | 'off' {
  if (phase === 'connected') return 'ok';
  if (phase === 'failed') return 'bad';
  if (phase === 'closed') return 'off';
  return 'busy';
}
