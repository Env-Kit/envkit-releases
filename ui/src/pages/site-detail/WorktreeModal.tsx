import { prettifyError } from '@/lib/pretty-error';
import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate } from 'react-router-dom';
import { Button, Field, Hint, Radio, Toggle } from '@/components/ui/primitives';
import { Combobox } from '@/components/ui/Combobox';
import { Modal } from '@/components/ui/Modal';
import { envkit } from '@/lib/envkit';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { WORKTREES_DIR, WORKTREE_DB_MODES, worktreeHostname, type WorktreeDbMode } from '../../../../shared/worktree';
import { httpsUrl } from '@shared/site-url';
import { configHttpsPort, siteAuthority } from '@/lib/site-url';

const DB_MODE_LABEL: Record<WorktreeDbMode, string> = {
  shared: 'siteDetail.git.worktreeDbShared',
  clone: 'siteDetail.git.worktreeDbClone',
  empty: 'siteDetail.git.worktreeDbEmpty',
};

/**
 * "Open a branch as a subdomain": checks the branch out as a git worktree
 * inside the project (git-ignored) and serves it at `<branch>.<site host>`.
 * The branch shares the parent's database, or gets its own copy / an empty
 * one (APP-6) that EnvKit names after the branch.
 */
export function WorktreeModal({
  open,
  onClose,
  name,
  hostname,
  branches,
}: {
  open: boolean;
  onClose: () => void;
  name: string;
  hostname: string;
  branches: string[];
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const navigate = useNavigate();
  const { config, refresh } = useStore();
  const [branch, setBranch] = useState('');
  const [dbMode, setDbMode] = useState<WorktreeDbMode>('shared');
  const [replaceDb, setReplaceDb] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!open) return;
    setBranch('');
    setDbMode('shared');
    setReplaceDb(false);
  }, [open]);

  const host = worktreeHostname(hostname, branch.trim());

  const submit = async () => {
    if (!host || busy) return;
    setBusy(true);
    try {
      const r = await envkit.sitesActions.createWorktree(
        name,
        branch.trim(),
        dbMode === 'shared' ? undefined : { ownDatabase: dbMode, replaceDatabase: replaceDb },
      );
      await refresh();
      toast.success(
        r.ownDatabase
          ? t('siteDetail.git.worktreeCreatedDb', { host: siteAuthority(r.hostname, config), db: r.ownDatabase.name })
          : t('siteDetail.git.worktreeCreated', { host: siteAuthority(r.hostname, config) }),
      );
      if (r.warnings?.includes('shared_redis_prefix')) {
        toast.warning(t('siteDetail.git.worktreeSharedRedis', { parent: name }));
      }
      onClose();
      navigate(`/sites/${encodeURIComponent(r.site)}`);
    } catch (err) {
      toast.error(prettifyError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal open={open} onClose={onClose} title={t('siteDetail.git.worktreeTitle')}>
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <Hint>{t('siteDetail.git.worktreeHint', { dir: `${WORKTREES_DIR}/` })}</Hint>
        <Field label={t('siteDetail.git.branch')}>
          <Combobox
            dir="ltr"
            value={branch}
            options={branches.map((b) => ({ value: b }))}
            autoFocus
            spellCheck={false}
            placeholder="feature/login"
            onChange={setBranch}
            className="font-mono"
          />
        </Field>
        <p className="min-h-5 truncate font-mono rtl:text-right text-xs text-text-secondary" dir="ltr">
          {host ? httpsUrl(host, configHttpsPort(config)) : ''}
        </p>
        <fieldset className="flex flex-col gap-1.5 text-sm" disabled={busy}>
          <legend className="mb-1.5 text-text-secondary">{t('siteDetail.git.worktreeDbLabel')}</legend>
          {WORKTREE_DB_MODES.map((mode) => (
            <label key={mode} className="flex cursor-pointer items-center gap-2.5 text-foreground">
              <Radio
                name={`worktree-db-${name}`}
                value={mode}
                checked={dbMode === mode}
                onChange={() => setDbMode(mode)}
              />
              {t(DB_MODE_LABEL[mode])}
            </label>
          ))}
        </fieldset>
        {dbMode !== 'shared' && (
          <div className="flex flex-col gap-2 rounded-lg border border-border bg-surface/40 p-3">
            <Hint className="text-xs">{t('siteDetail.git.worktreeDbNote')}</Hint>
            <Toggle
              checked={replaceDb}
              disabled={busy}
              onChange={setReplaceDb}
              label={t('siteDetail.git.worktreeDbReplace')}
            />
          </div>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          <Button size="sm" type="button" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button size="sm" variant="primary" type="submit" busy={busy} disabled={!host}>
            {t('siteDetail.git.worktreeCreate')}
          </Button>
        </div>
      </form>
    </Modal>
  );
}
