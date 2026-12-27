import { extensions } from '@extensions';
import { loadParts, page, type RoutePage } from './route-page';

/**
 * One loader per route page, shared by the route table (App.tsx) and the chunk
 * warm-up (prefetch-routes.ts), which remembers each page component once its
 * chunk has loaded (route-page.ts says why).
 */

/** A page together with what an extension draws in it, so nothing of it appears late. */
async function withParts<T>(importer: Promise<T>, parts: Parameters<typeof loadParts>[0]): Promise<T> {
  const [m] = await Promise.all([importer, loadParts(parts)]);
  return m;
}
const settingsParts = () => [...extensions.settingsAppearance, ...extensions.settingsAbout, ...extensions.settingsGroups.flatMap((g) => g.items.map((i) => i.Panel))];
const serversParts = () => [...extensions.dialogs, ...extensions.serversViews.map((v) => v.Page), ...extensions.serverActions.map((a) => a.Dialog)];

export const ROUTE_PAGES = {
  Dashboard: page(() => import('@/pages/Dashboard').then((m) => m.Dashboard)),
  Sites: page(() => withParts(import('@/pages/Sites'), extensions.dialogs).then((m) => m.Sites)),
  SiteDetail: page(() => withParts(import('@/pages/SiteDetail'), [...extensions.dialogs, ...extensions.siteSections.map((s) => s.Page)]).then((m) => m.SiteDetail)),
  Services: page(() => import('@/pages/Services').then((m) => m.Services)),
  ServicesLayout: page(() => import('@/pages/ServicesLayout').then((m) => m.ServicesLayout)),
  Databases: page(() => import('@/pages/Databases').then((m) => m.Databases)),
  ServiceDetail: page(() => import('@/pages/ServiceDetail').then((m) => m.ServiceDetail)),
  Logs: page(() => import('@/pages/Logs').then((m) => m.Logs)),
  Mailpit: page(() => import('@/pages/Mailpit').then((m) => m.Mailpit)),
  Settings: page(() => withParts(import('@/pages/Settings'), settingsParts()).then((m) => m.Settings)),
  Tools: page(() => import('@/pages/Tools').then((m) => m.Tools)),
  Cron: page(() => import('@/pages/Cron').then((m) => m.Cron)),
  Monitor: page(() => import('@/pages/Monitor').then((m) => m.Monitor)),
  Dumps: page(() => import('@/pages/Dumps').then((m) => m.Dumps)),
  Secrets: page(() => import('@/pages/Secrets').then((m) => m.Secrets)),
  Ai: page(() => import('@/pages/Ai').then((m) => m.Ai)),
  // Servers → SSH (the sidebar's Servers).
  Ssh: page(() => withParts(import('@/pages/ssh/SshSection'), serversParts()).then((m) => m.SshSection)),
  // Files: servers' files over SFTP (connections rail + file list; this computer on demand).
  Files: page(() => import('@/pages/files/FilesPage').then((m) => m.FilesPage)),
} satisfies Record<string, RoutePage>;
