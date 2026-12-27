import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import type { RunRecord } from '@shared/ai-ops';
import { deleteBlocker } from '@/lib/ai-runs-filter';
import { envkit } from '@/lib/envkit';
import { useSeenFeature } from '@/lib/seen-feature';
import { useToast } from '@/lib/toast';
import { useConfirm } from '@/lib/use-confirm';
import { errorMessage } from './parts';

/** The "new" dot id for run delete / clear / filters (shipped after 1.0.1). */
export const RUNS_MANAGE_FEATURE_ID = 'feat-ai-runs-manage';

/**
 * Deleting runs, asked first: one run (`remove`) or every finished run in a list
 * (`clear`). The engine refuses runs in progress and runs whose sandbox waits for
 * Merge / Discard; `blockedReason` names that before the user asks.
 */
export function useRunDelete(): {
  remove: (run: RunRecord, after?: () => void) => void;
  clear: (runs: RunRecord[]) => void;
  blockedReason: (run: RunRecord) => string | null;
  dialog: ReactNode;
  seen: boolean;
  markSeen: () => void;
} {
  const { t } = useTranslation();
  const toast = useToast();
  const { confirm, dialog } = useConfirm();
  const { seen, markSeen } = useSeenFeature(RUNS_MANAGE_FEATURE_ID);

  const blockedReason = (run: RunRecord) => {
    const why = deleteBlocker(run);
    return why === 'running' ? t('ai.bots.manage.blockedRunning') : why === 'sandbox' ? t('ai.bots.manage.blockedSandbox') : null;
  };

  const run = async (ids: string[], single: boolean, after?: () => void) => {
    try {
      const res = await envkit.aiops.delete(ids);
      if (single) {
        if (res.deleted.length) {
          toast.success(t('ai.bots.manage.deleted'));
          after?.();
        } else if (res.skipped[0]) toast.error(res.skipped[0].reason, { reported: false });
        return;
      }
      if (res.deleted.length) toast.success(t('ai.bots.manage.cleared', { count: res.deleted.length }));
      if (res.skipped.length) toast.info(t('ai.bots.manage.kept', { count: res.skipped.length }));
    } catch (err) {
      toast.error(errorMessage(err), { reported: false });
    }
  };

  const remove = (target: RunRecord, after?: () => void) => {
    markSeen();
    void confirm({
      title: t('ai.bots.manage.deleteTitle'),
      message: t('ai.bots.manage.deleteBody'),
      confirmLabel: t('ai.bots.manage.delete'),
      variant: 'danger',
    }).then((ok) => {
      if (ok) void run([target.id], true, after);
    });
  };

  const clear = (runs: RunRecord[]) => {
    markSeen();
    const ids = runs.filter((r) => !deleteBlocker(r)).map((r) => r.id);
    if (ids.length === 0) return;
    void confirm({
      title: t('ai.bots.manage.clearTitle'),
      message: t('ai.bots.manage.clearBody', { count: ids.length }),
      confirmLabel: t('ai.bots.manage.clear'),
      variant: 'danger',
    }).then((ok) => {
      if (ok) void run(ids, false);
    });
  };

  return { remove, clear, blockedReason, dialog, seen, markSeen };
}
