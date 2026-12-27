import { envkit } from '@/lib/envkit';
import { getInitialTheme } from '@/lib/theme';

/** Resolve + open a service's log in the pop-out window. Returns false if none yet. */
export async function openServiceLog(bundledId: string): Promise<boolean> {
  const logId = await envkit.logs.resolveForService(bundledId);
  if (!logId) return false;
  const sources = await envkit.logs.list();
  const src = sources.find((s) => s.id === logId);
  await envkit.logs.open(logId, src?.label ?? 'Log', getInitialTheme());
  return true;
}

/** Open a Node site's live dev-server output in the pop-out log window. */
export async function openDevServerLog(siteName: string): Promise<boolean> {
  const id = `dev:${siteName}`;
  const sources = await envkit.logs.list();
  const src = sources.find((s) => s.id === id);
  if (!src) return false;
  await envkit.logs.open(id, src.label ?? 'Dev server', getInitialTheme());
  return true;
}

/** Open a Laravel site's Octane server output in the pop-out log window. */
export async function openOctaneLog(siteName: string): Promise<boolean> {
  const id = `octane:${siteName}`;
  const sources = await envkit.logs.list();
  const src = sources.find((s) => s.id === id);
  if (!src) return false;
  await envkit.logs.open(id, src.label ?? 'Octane', getInitialTheme());
  return true;
}

/** Resolve + open a log source by id in the pop-out window. */
export async function openLogById(logId: string, fallbackLabel: string): Promise<void> {
  const sources = await envkit.logs.list();
  const src = sources.find((s) => s.id === logId);
  await envkit.logs.open(logId, src?.label ?? fallbackLabel, getInitialTheme());
}

/** Resolve + open a site's Laravel log in the pop-out window. Returns false if none. */
export async function openSiteLog(siteName: string): Promise<boolean> {
  const logId = await envkit.site.resolveLog(siteName);
  if (!logId) return false;
  const sources = await envkit.logs.list();
  const src = sources.find((s) => s.id === logId);
  await envkit.logs.open(logId, src?.label ?? 'Laravel log', getInitialTheme());
  return true;
}
