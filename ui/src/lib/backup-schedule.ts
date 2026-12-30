import { useCallback, useEffect, useState } from 'react';
import type { SiteBackupProblem, SiteBackupSchedule } from '../../../shared/ipc';
import { ltr } from './bidi';
import { errorMessage } from './error-text';
import { envkit } from './envkit';

const gb = (n: number) => (n / 1e9).toFixed(1);

/** Why the last automatic backup failed, as a text key and its values. */
export function backupProblemText(p: SiteBackupProblem): { key: string; params: Record<string, string> } {
  const key = `siteDetail.backups.auto.problem.${p.code}`;
  switch (p.code) {
    case 'folderMissing':
    case 'folderSilent':
    case 'diskFilled':
      return { key, params: { folder: ltr(p.folder ?? '') } };
    case 'diskFull':
      return { key, params: { folder: ltr(p.folder ?? ''), free: gb(p.free ?? 0), need: gb(p.need ?? 0) } };
    case 'tooLong':
      return { key, params: { hours: String(p.hours ?? '') } };
    default:
      // The engine's own text (a file that can't be read, a dump that failed).
      return { key: 'siteDetail.backups.auto.problem.other', params: { reason: ltr(p.message) } };
  }
}

/** The last automatic backup failed or lacks its database, and the schedule is still on. */
export const backupTrouble = (s: SiteBackupSchedule | null): boolean => !!s?.enabled && !!s.last && s.last.status !== 'ok';

/**
 * A site's automatic backup, read once and again when envkitd says that it changed (no poll).
 * `check` also asks whether its folder is there.
 */
export function useBackupSchedule(name: string, { check = false, skip = false }: { check?: boolean; skip?: boolean } = {}) {
  const [schedule, setSchedule] = useState<SiteBackupSchedule | null>(null);
  const [error, setError] = useState<string | null>(null);

  const reload = useCallback(async () => {
    try {
      setSchedule(await envkit.backup.schedule(name, { check }));
      setError(null);
    } catch (e) {
      setError(errorMessage(e));
    }
  }, [name, check]);

  useEffect(() => {
    if (skip) return;
    let live = true;
    const read = () =>
      envkit.backup
        .schedule(name, { check })
        .then((s) => {
          if (!live) return;
          setSchedule(s);
          setError(null);
        })
        .catch((e: unknown) => live && setError(errorMessage(e)));
    setSchedule(null);
    void read();
    const off = envkit.backup.onScheduleChanged((ev) => {
      if (ev.site === name) void read();
    });
    return () => {
      live = false;
      off();
    };
  }, [name, check, skip]);

  return { schedule, setSchedule, error, reload };
}
