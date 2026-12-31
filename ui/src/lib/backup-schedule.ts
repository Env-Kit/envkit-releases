import { useCallback, useEffect, useRef, useState } from 'react';
import type { SiteBackupProblem, SiteBackupSchedule, SiteBackupSchedulePatch } from '../../../shared/ipc';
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
    case 'siteSilent':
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

  // Only the newest question's answer counts: an older read must not undo a save.
  const newest = useRef(0);

  const reload = useCallback(async () => {
    const mine = ++newest.current;
    try {
      const s = await envkit.backup.schedule(name, { check });
      if (mine !== newest.current) return;
      setSchedule(s);
      setError(null);
    } catch (e) {
      if (mine === newest.current) setError(errorMessage(e));
    }
  }, [name, check]);

  /** Saves the settings in `patch`; the caller shows a failure. */
  const save = useCallback(
    async (patch: SiteBackupSchedulePatch) => {
      const mine = ++newest.current;
      try {
        const s = await envkit.backup.setSchedule(name, patch);
        if (mine === newest.current) setSchedule(s);
      } catch (e) {
        // The read this may have replaced.
        if (mine === newest.current) void reload();
        throw e;
      }
    },
    [name, reload],
  );

  useEffect(() => {
    if (skip) return;
    setSchedule(null);
    void reload();
    const off = envkit.backup.onScheduleChanged((ev) => {
      // Without a site: the window was reconnected and may have missed some.
      if (!ev.site || ev.site === name) void reload();
    });
    return () => {
      newest.current++;
      off();
    };
  }, [name, skip, reload]);

  return { schedule, save, error, reload };
}
