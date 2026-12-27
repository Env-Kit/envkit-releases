import { extensions } from '@extensions';
import type { IconName } from '../Icon';

/** Servers → SSH (the saved sessions): link here by this, never by a literal. */
export const SERVERS_ROUTE = '/servers';

/** The group folded on a new install. */
export const MORE_GROUP_ID = 'more';

export interface NavItem {
  to: string;
  key: string;
  icon: IconName;
  /** i18n key of a text pill (e.g. "New") shown after the label. */
  badge?: string;
  /** Seen-feature id: a green dot until the user opens the item once. */
  newId?: string;
  /** A hook: whether the item is shown now (none: always). Only for an extension's items. */
  useShown?: () => boolean;
  /** Shown only when the engine has the Secrets vault (the new app's envkitd; not classic). */
  secretsApi?: boolean;
  /** Shown only when the engine has Files (envkitd's files.* ops; not classic). */
  filesApi?: boolean;
}

export interface NavGroup {
  id: string;
  /** i18n key of the quiet section label; the first group has none (home). */
  labelKey?: string;
  items: NavItem[];
}

/**
 * The main rail, grouped by what the user is doing:
 * home (no label) → the stack they run → what their app emits → the rest. Settings is not a destination of the same kind and lives apart
 * at the foot of the rail (SETTINGS_ITEM).
 */
export const NAV_GROUPS: NavGroup[] = [
  {
    id: 'home',
    items: [
      { to: '/', key: 'nav.dashboard', icon: 'navDashboard' },
      // Green "new feature" dot points devs at the new per-site Debug + Tinker tabs.
      { to: '/sites', key: 'nav.sites', icon: 'navSites', newId: 'feat-site-debug-window' },
    ],
  },
  {
    id: 'stack',
    labelKey: 'sidebar.groupStack',
    items: [
      { to: '/services', key: 'nav.services', icon: 'navServices' },
      { to: '/databases', key: 'nav.databases', icon: 'navDatabases' },
      { to: '/tools', key: 'nav.tools', icon: 'tools' },
      { to: '/monitor', key: 'nav.monitor', icon: 'pulse' },
      { to: '/ai', key: 'nav.ai', icon: 'sparkles' },
    ],
  },
  {
    id: 'debug',
    labelKey: 'sidebar.groupDebug',
    items: [
      { to: '/logs', key: 'nav.logs', icon: 'navLogs' },
      { to: '/dumps', key: 'nav.dumps', icon: 'code' },
      { to: '/mailpit', key: 'nav.mailpit', icon: 'mail' },
    ],
  },
  {
    // What a first project doesn't need: folded on a new install (lib/fresh-install.ts), open for
    // everyone who had these rows before, and remembered from then on.
    id: MORE_GROUP_ID,
    labelKey: 'sidebar.groupMore',
    items: [
      // Secrets (API keys, tokens, passwords per project; envkit-core vault.rs). New in 1.0.12:
      // remove the NEW pill two releases later.
      { to: '/secrets', key: 'nav.secrets', icon: 'lock', secretsApi: true, badge: 'nav.newBadge' },
      { to: '/cron', key: 'nav.cron', icon: 'clock' },
      // Servers → the SSH section (sessions, terminal tabs, the SFTP panel); NEW pill since the
      // next release after 0.34.0-beta.15, remove it two releases later.
      { to: SERVERS_ROUTE, key: 'nav.servers', icon: 'terminal', badge: 'nav.newBadge' },
      // Files: servers over SFTP (a connections rail, the files across the page, this computer on
      // demand), with a transfer queue. New in
      // 1.0.12 (after 1.0.11): remove the NEW pill two releases later.
      { to: '/files', key: 'nav.files', icon: 'folder', filesApi: true, badge: 'nav.newBadge' },
      ...extensions.nav,
    ],
  },
];

export const SETTINGS_ITEM: NavItem = { to: '/settings', key: 'nav.settings', icon: 'settings' };

/**
 * The Sites count pill: `'!'` when the engine failed to boot, nothing while
 * status is still loading or there are no sites (an empty rail stays calm),
 * otherwise the site count.
 */
export function sitesBadge(
  siteCount: number | null,
  bootError: boolean,
): { text: string; tone: 'danger' | 'neutral' } | null {
  if (bootError) return { text: '!', tone: 'danger' };
  if (siteCount == null || siteCount <= 0) return null;
  return { text: siteCount > 999 ? '999+' : String(siteCount), tone: 'neutral' };
}

/** The items whose own rule hides them now. The list is fixed, so its hooks always run in the same order. */
export function useAbsentItems(): string[] {
  return extensions.nav.filter((i) => (i.useShown ? !i.useShown() : false)).map((i) => i.to);
}

/** Mirrors react-router NavLink's active matching (exact for '/', prefix otherwise). */
export function isNavActive(to: string, pathname: string): boolean {
  return to === '/' ? pathname === '/' : pathname === to || pathname.startsWith(`${to}/`);
}

/** Where the folded section groups are remembered (a JSON list of group ids). */
export const FOLDED_GROUPS_KEY = 'envkit.sidebar.foldedGroups';

/** The folded group ids saved in `raw`; anything unreadable is "none folded". */
export function parseFoldedGroups(raw: string | null): Set<string> {
  if (!raw) return new Set();
  try {
    const v: unknown = JSON.parse(raw);
    const known = new Set(NAV_GROUPS.filter((g) => g.labelKey).map((g) => g.id));
    if (!Array.isArray(v)) return new Set();
    // "Live" became part of "More" (1.0.15): who folded it keeps its rows folded.
    return new Set(v.map((x: unknown) => (x === 'live' ? MORE_GROUP_ID : x)).filter((x): x is string => typeof x === 'string' && known.has(x)));
  } catch {
    return new Set();
  }
}

/** `folded` with `id` flipped (a new set, for React state). */
export function toggleFoldedGroup(folded: Set<string>, id: string): Set<string> {
  const next = new Set(folded);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  return next;
}

/**
 * The rows a group shows: all of them, or, folded, only the page you are on (so the rail always
 * says where you are). The icon rail never folds: it shows every icon.
 */
export function shownGroupItems(items: NavItem[], folded: boolean, pathname: string): NavItem[] {
  return folded ? items.filter((i) => isNavActive(i.to, pathname)) : items;
}

/**
 * The rail's width, open and collapsed to icons (px). 216: the longest label with a NEW badge in
 * all seven languages ("Servidores  NUEVO", es) still fits with ~10 px to spare, measured in the
 * renderer at 1.0.12 (it was 256 and felt wide on a Mac). The title bar's brand column follows it.
 */
export const SIDEBAR_WIDTH_PX = 216;
export const SIDEBAR_COLLAPSED_PX = 64;
