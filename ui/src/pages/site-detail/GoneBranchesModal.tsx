import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Checkbox } from '@/components/ui/primitives';
import { Modal } from '@/components/ui/Modal';
import { envkit } from '@/lib/envkit';
import { prettifyError } from '@/lib/pretty-error';
import { useToast } from '@/lib/toast';
import { defaultCleanupSelection, goneRemotes, type GoneBranchRow } from '@/lib/git-branch-picker';
import { cn } from '@/lib/utils';
import type { GitBranchDeleteResult } from '@shared/ipc';

/**
 * "Clean up" for local branches whose upstream was deleted on the remote. Every
 * deletable branch starts ticked; the current branch and branches open in
 * another worktree are listed but can never be ticked. Delete is `git branch -d`:
 * a branch with unmerged commits is kept and says so in its row, with a
 * separate "Delete anyway" (`git branch -D`) that asks first, inline, naming the
 * branch and how many commits would be lost. Nothing on the remote is touched.
 */
export function GoneBranchesModal({
  open,
  onClose,
  site,
  rows,
  onChanged,
}: {
  open: boolean;
  onClose: () => void;
  site: string;
  rows: GoneBranchRow[];
  /** Re-read the Git overview (deleted rows disappear from `rows`). */
  onChanged: () => Promise<void>;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [unchecked, setUnchecked] = useState<Set<string>>(new Set());
  const [results, setResults] = useState<Record<string, GitBranchDeleteResult>>({});
  const [confirming, setConfirming] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  // A fresh dialog every time it opens: everything deletable ticked again.
  useEffect(() => {
    if (!open) return;
    setUnchecked(new Set());
    setResults({});
    setConfirming(null);
  }, [open]);

  // Once every branch is gone (deleted here or elsewhere) there is nothing to show.
  useEffect(() => {
    if (open && rows.length === 0 && !busy) onClose();
  }, [open, rows.length, busy, onClose]);

  const deletable = useMemo(() => defaultCleanupSelection(rows), [rows]);
  const selected = deletable.filter((n) => !unchecked.has(n) && !results[n]?.unmerged);
  const running = busy !== null;

  const toggle = (branch: string, on: boolean) =>
    setUnchecked((prev) => {
      const next = new Set(prev);
      if (on) next.delete(branch);
      else next.add(branch);
      return next;
    });

  const deleteSelected = async () => {
    if (selected.length === 0 || running) return;
    setBusy('delete');
    try {
      const r = await envkit.site.gitRun(site, 'deleteGoneBranches', { branches: selected });
      const list = r.results ?? [];
      setResults((prev) => ({ ...prev, ...Object.fromEntries(list.map((x) => [x.branch, x])) }));
      const deleted = list.filter((x) => x.deleted).length;
      if (deleted > 0) toast.success(t('siteDetail.git.cleanupDeleted', { count: deleted }));
      await onChanged();
    } catch (err) {
      toast.error(prettifyError(err));
    } finally {
      setBusy(null);
    }
  };

  const forceDelete = async (branch: string) => {
    if (running) return;
    setBusy(branch);
    try {
      await envkit.site.gitRun(site, 'forceDeleteGoneBranch', { branch });
      toast.success(t('siteDetail.git.forceDeleted', { branch }));
      setConfirming(null);
      setResults((prev) => {
        const next = { ...prev };
        delete next[branch];
        return next;
      });
      await onChanged();
    } catch (err) {
      toast.error(prettifyError(err));
    } finally {
      setBusy(null);
    }
  };

  const unmergedText = (x: GitBranchDeleteResult) =>
    x.unmergedCount && x.base
      ? t('siteDetail.git.cleanupUnmerged', { count: x.unmergedCount, base: x.base })
      : t('siteDetail.git.cleanupUnmergedUnknown');

  const confirmText = (branch: string, x: GitBranchDeleteResult) =>
    x.unmergedCount
      ? t('siteDetail.git.forceConfirm', { count: x.unmergedCount, branch })
      : t('siteDetail.git.forceConfirmUnknown', { branch });

  return (
    <Modal open={open && rows.length > 0} onClose={onClose} title={t('siteDetail.git.cleanupTitle')} className="max-w-lg">
      <p className="text-sm text-text-secondary">
        {t('siteDetail.git.cleanupIntro', { remote: goneRemotes(rows) })}
      </p>
      <ul className="mt-4 flex max-h-80 flex-col overflow-y-auto rounded-lg border border-border">
        {rows.map(({ branch: b, protectedReason }) => {
          const id = `gone-branch-${b.name}`;
          const result = results[b.name];
          const isConfirming = confirming === b.name && result?.unmerged;
          return (
            <li key={b.name} className="flex flex-col gap-2 border-b border-border/60 px-3 py-2.5 last:border-0">
              <div className="flex items-center gap-3">
                <Checkbox
                  id={id}
                  checked={!protectedReason && !result?.unmerged && !unchecked.has(b.name)}
                  disabled={running || !!protectedReason || !!result?.unmerged}
                  onChange={(e) => toggle(b.name, e.target.checked)}
                />
                <label
                  htmlFor={id}
                  className={cn('min-w-0 flex-1', protectedReason ? 'cursor-not-allowed opacity-70' : 'cursor-pointer')}
                >
                  {/* <bdi> keeps a name's slashes/dashes in order inside an RTL row. */}
                  <span className="block truncate font-mono text-xs text-foreground">
                    <bdi>{b.name}</bdi>
                  </span>
                  <span className="block truncate text-xs text-text-muted">
                    {protectedReason === 'current'
                      ? t('siteDetail.git.cleanupProtectedCurrent')
                      : protectedReason === 'worktree'
                        ? t('siteDetail.git.cleanupProtectedWorktree', { path: b.worktreePath })
                        : t('siteDetail.git.branchGoneHint', { upstream: b.upstream })}
                  </span>
                </label>
                {result?.unmerged && !isConfirming && (
                  <Button size="sm" variant="ghost" disabled={running} onClick={() => setConfirming(b.name)}>
                    {t('siteDetail.git.deleteAnyway')}
                  </Button>
                )}
              </div>

              {result && !result.deleted && (
                <p
                  role="status"
                  className="ps-7 text-xs text-warning"
                  title={result.output || undefined}
                >
                  {result.unmerged
                    ? unmergedText(result)
                    : t('siteDetail.git.cleanupFailed', { error: result.output })}
                </p>
              )}

              {isConfirming && result && (
                <div role="alertdialog" aria-label={t('siteDetail.git.deleteAnyway')} className="ms-7 rounded-md border border-danger/40 bg-danger/5 p-2.5">
                  <p className="text-xs text-foreground">{confirmText(b.name, result)}</p>
                  <div className="mt-2 flex flex-wrap justify-end gap-2">
                    <Button size="sm" variant="ghost" disabled={running} onClick={() => setConfirming(null)}>
                      {t('common.cancel')}
                    </Button>
                    <Button size="sm" variant="danger" busy={busy === b.name} disabled={running} onClick={() => void forceDelete(b.name)}>
                      {t('siteDetail.git.forceConfirmButton')}
                    </Button>
                  </div>
                </div>
              )}
            </li>
          );
        })}
      </ul>
      <p className="mt-3 text-xs text-text-muted">{t('siteDetail.git.cleanupRemoteSafe')}</p>
      <div className="mt-5 flex flex-wrap items-center justify-end gap-2">
        <Button variant="ghost" onClick={onClose} disabled={running}>
          {t('common.cancel')}
        </Button>
        <Button
          variant="primary"
          busy={busy === 'delete'}
          disabled={running || selected.length === 0}
          onClick={() => void deleteSelected()}
        >
          {t('siteDetail.git.cleanupDelete', { count: selected.length })}
        </Button>
      </div>
    </Modal>
  );
}
