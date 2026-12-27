/**
 * The places where a build of EnvKit may add something of its own. A build names one extension
 * folder (vite.config.ts); its index.ts exports `extensions`, a plain object of this type, and the
 * pages read it through `@extensions`. Without a folder that is none/index.ts: empty lists, and
 * nothing of an extension is in the build. Everything here is known when the app is built: no
 * registration, no loading at run time.
 *
 * Its texts are in locales.ts of the same folder (lib/locales.ts merges them) and its styles in
 * the stylesheet globals.css imports as `@extensions/styles.css`.
 */
import type { ComponentType } from 'react';
import type { OverflowMenuItem } from '@/components/ui/OverflowMenu';
import type { IconName } from '@/components/Icon';
import type { NavItem } from '@/components/shell/nav';
import type { LoadedPart, RoutePage } from '@/lib/route-page';
import type { ConnectRequest } from '@/pages/ssh/SessionsHome';
import type { SshAiSettings, SshSession, SshSessionsList } from '@shared/ssh';

/** Pages under one address. */
export interface ExtensionPages {
  /** The first part of their address; a sidebar item with the same one warms their chunks. */
  base: string;
  /** The title bar's text for all of them. */
  titleKey: string;
  /** They draw their own header: no title bar over them. */
  ownHeader?: boolean;
  routes: { path: string; page: RoutePage }[];
}

/** An item at the end of the sidebar's last group. */
export interface ExtensionNavItem extends NavItem {
  /** Settings → Appearance can hide it. */
  hideable?: boolean;
}

/** A section of Settings; the group is drawn under its own heading, after the built-in ones. */
export interface ExtensionSettingsSection {
  id: string;
  icon: IconName;
  labelKey: string;
  descKey: string;
  /** Seen-feature id: a dot until the section was opened. */
  newId?: string;
  available: () => boolean;
  Panel: LoadedPart;
}
export interface ExtensionSettingsGroup {
  id: string;
  labelKey: string;
  items: ExtensionSettingsSection[];
}

/** What a site's menu knows about the site. */
export interface MenuSite {
  name: string;
  isProxy: boolean;
}
/** One item of a site's ⋯ menu (the Sites cards and the site's page), before Hide and Remove. */
export interface SiteMenuExtra {
  /** The item for a site, or null. `openSection` is there on the site's own page. */
  itemFor: (site: MenuSite, openSection?: (id: string) => void) => OverflowMenuItem | null;
  /** The menu was opened. */
  onOpen?: () => void;
}

/** A section of a site's page, after Overview (`?tab=<id>` opens it). */
export interface SiteSection {
  id: string;
  labelKey: string;
  icon: IconName;
  newId?: string;
  /** Not asked for a proxy site or one whose folder can't be a site: they have none. */
  available: () => boolean;
  Page: LoadedPart<{ name: string; framework: string }>;
}

/** A server that is ready to connect to: EnvKit's key, root, port 22; not one of the saved sessions. */
export interface ReadyServer {
  id: string;
  name: string;
  host: string;
  status: string | null;
}
/** Where ready servers come from: a group on top of the session list. */
export interface ServerSource {
  /** Its filter, the address parameter that connects to one of its servers (`?<id>=<server>&host=&name=`), and the first part of a server's id in the AI log. */
  id: string;
  /** A name in the status bar of its tabs (not translated). */
  name: string;
  /** The field of a tab and of a quick connection that holds the server's id. */
  field: string;
  titleKey: string;
  tagKey: string;
  noteKey: string;
  Mark: ComponentType<{ size?: number }>;
  Status: ComponentType<{ status: string }>;
  load: () => Promise<ReadyServer[]>;
  /** AI tools on its servers: which are allowed, the switch, and the text that turns one off. */
  aiAllowed: (settings: SshAiSettings) => string[];
  setAi: (server: ReadyServer, allowed: boolean) => Promise<SshAiSettings>;
  aiOffKey: string;
}

/** A list of its own on the Servers page, beside the sessions (`?view=<id>` opens it). */
export interface ServersView {
  id: string;
  groupKey: string;
  labelKey: string;
  icon: IconName;
  /** The number behind its name; 0 leaves it out. */
  count: (list: SshSessionsList | null) => number;
  Page: LoadedPart<{ sessions: SshSession[]; onConnect: (r: ConnectRequest) => Promise<void>; query: string; onQuery: (q: string) => void }>;
}

/** An item in the menu of every server. */
export interface ServerAction {
  id: string;
  labelKey: string;
  icon: IconName;
  available: () => boolean;
  Dialog: LoadedPart<{ server: { host: string; port: number }; onClose: () => void }>;
}

export interface Extensions {
  pages: ExtensionPages[];
  nav: ExtensionNavItem[];
  /** Mounted once in the main window, inside the router and the stores. */
  shell: LoadedPart[];
  settingsGroups: ExtensionSettingsGroup[];
  /** At the end of Settings → General → Appearance. */
  settingsAppearance: LoadedPart[];
  /** Switches at the end of Settings → General → About, before usage data. */
  settingsAbout: LoadedPart[];
  /** Hooks: every one runs on each render of a page with site menus. */
  siteMenu: (() => SiteMenuExtra)[];
  siteSections: SiteSection[];
  /** Mounted once on each page that starts something from a menu: Sites, a site, Servers. */
  dialogs: LoadedPart[];
  serverSources: ServerSource[];
  serversViews: ServersView[];
  serverActions: ServerAction[];
}

/** Texts per language, in the shape of lib/locales/<code>.ts. */
export type ExtensionTexts = { translation: Record<string, unknown> };
export interface ExtensionLocales {
  en: ExtensionTexts;
  loaders: Record<string, () => Promise<{ default: ExtensionTexts }>>;
}

