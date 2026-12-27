import type { TFunction } from 'i18next';
import { ltr, ltrList } from '@/lib/bidi';
import { dbViewPath } from '@/lib/databases-view';
import type { SiteDeleteProblem, SiteDeleteResult } from '@shared/site-delete';

export interface RemovedNotice {
  tone: 'success' | 'info' | 'warning' | 'error';
  text: string;
  /** The user has something left to do by hand: the toast stays until closed. */
  sticky?: boolean;
  /** Where the snapshot of a dropped database is (a hash route). */
  snapshots?: string;
}

/** An empty folder that goes by itself is only worth knowing; something kept is a warning (the
 *  site itself is gone, which is what was asked for); a database that failed to go is an error. */
const TONE: Record<SiteDeleteProblem['code'], RemovedNotice['tone']> = {
  emptyFolder: 'info',
  filesAside: 'info',
  emptyFolderRefused: 'warning',
  folderUsed: 'warning',
  dbOtherPort: 'warning',
  dbOwnMysql: 'warning',
  dbShared: 'warning',
  dbOtherVersion: 'warning',
  filesHeld: 'warning',
  filesKept: 'warning',
  dbFailed: 'error',
};
const ORDER: RemovedNotice['tone'][] = ['success', 'info', 'warning', 'error'];

function sentence(p: SiteDeleteProblem, t: TFunction): string {
  // A newer engine's code: its own words.
  if (!(p.code in TONE)) return p.message;
  if (p.code === 'dbOtherVersion') {
    return t('databases.dropSnapshot.keptOtherVersion', { database: ltr(p.params.database), server: ltr(p.params.server) });
  }
  const programs = 'programs' in p.params ? p.params.programs : undefined;
  const key = programs?.length === 0 ? `${p.code}Unknown` : p.code;
  const params = Object.fromEntries(
    Object.entries(p.params).map(([k, v]) => [k, Array.isArray(v) ? ltrList(v) : k === 'path' || k === 'database' ? ltr(String(v)) : v]),
  );
  return t(`sites.removeDialog.result.${key}`, { ...params, defaultValue: p.message });
}

/** The one toast after a site was removed: what happened to it, then what is left, if anything. */
export function removedNotice(name: string, result: SiteDeleteResult | null, t: TFunction): RemovedNotice {
  const problems = result?.problems ?? [];
  // The classic app has only the English sentences.
  const plain = result && !result.problems ? result.errors : [];
  const codes = problems.map((p) => p.code);
  const head = result?.deletedRoot
    ? t('sites.removeDialog.deleted', { name })
    : result?.deleting
      ? t('sites.removeDialog.result.deleting', { name })
      : codes.includes('emptyFolder') && !codes.includes('filesAside')
        ? t('sites.removeDialog.result.filesDeleted', { name })
        : t('sites.removeDialog.removed', { name });
  const tones = [...problems.map((p) => TONE[p.code] ?? 'warning'), ...plain.map((): RemovedNotice['tone'] => 'error')];
  const tone = tones.reduce((worst, x) => (ORDER.indexOf(x) > ORDER.indexOf(worst) ? x : worst), 'success' as RemovedNotice['tone']);
  const copies = (result?.droppedDatabases ?? []).filter((d) => d.snapshotId);
  const kept = copies.length > 0 ? [t('databases.dropSnapshot.siteKept')] : [];
  // One: its own snapshots. More: the page that lists them.
  const snapshots = copies.length > 0 ? { snapshots: dbViewPath(copies[0].engine, undefined, copies.length === 1 ? copies[0].name : undefined) } : {};
  const sticky = tone === 'error' || codes.some((c) => c === 'filesHeld' || c === 'filesKept');
  return { tone, ...(sticky ? { sticky } : {}), ...snapshots, text: [head, ...kept, ...problems.map((p) => sentence(p, t)), ...plain].join(' ') };
}
