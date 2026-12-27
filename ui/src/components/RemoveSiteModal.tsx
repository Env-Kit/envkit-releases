import { useEffect, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import { Button, Callout, Hint, Input, Toggle } from '@/components/ui/primitives';
import { Modal } from '@/components/ui/Modal';
import { NameToType } from '@/components/ui/NameToType';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';
import { TakingSnapshot } from '@/components/TakingSnapshot';
import { prettifyError } from '@/lib/pretty-error';
import { removedNotice } from '@/lib/site-removed';
import { droppableDatabases, type SiteDeletePlan, type SiteDeleteResult } from '@shared/site-delete';

/**
 * Remove a site from EnvKit — and, on request, delete its folder and drop the
 * database(s) its own config names (envkit-releases #116). The default is the
 * old behaviour (unregister only); each destructive step is an explicit opt-in,
 * and deleting files asks for the site name to be typed.
 */
export function RemoveSiteModal({
  site,
  onClose,
  onRemoved,
}: {
  /** Null = closed. */
  site: { name: string; root: string } | null;
  onClose: () => void;
  /** The site is gone and the dialog closed: refresh, leave its page. The outcome's toast is shown here. */
  onRemoved: () => void | Promise<void>;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [plan, setPlan] = useState<SiteDeletePlan | null>(null);
  const [scanFailed, setScanFailed] = useState(false);
  const [scanAttempt, setScanAttempt] = useState(0);
  const [deleteFiles, setDeleteFiles] = useState(false);
  const [dropDatabases, setDropDatabases] = useState(false);
  const [typed, setTyped] = useState('');
  const [busy, setBusy] = useState(false);

  const open = site !== null;
  const name = site?.name ?? '';

  // By name and folder, not the object: the site page passes a fresh object on every render,
  // which re-read the plan on each refresh and, after a delete, asked for a site that was gone.
  const siteName = site?.name ?? null;
  const siteRoot = site?.root ?? null;
  useEffect(() => {
    if (siteName === null) return;
    let alive = true;
    setPlan(null);
    setScanFailed(false);
    setDeleteFiles(false);
    setDropDatabases(false);
    setTyped('');
    void envkit.sitesActions
      .deletePlan(siteName)
      .then((p) => {
        if (alive) setPlan(p);
      })
      .catch(() => {
        // No plan = the destructive options stay unavailable; plain remove still
        // works. Say the scan failed rather than claiming the folder is gone.
        if (alive) setScanFailed(true);
      });
    return () => {
      alive = false;
    };
    // siteRoot: the same name moved to another folder is another plan.
  }, [siteName, siteRoot, scanAttempt]);

  const canDeleteFiles = Boolean(plan?.rootExists && plan.rootBlocker === null);
  const databases = plan?.databases ?? [];
  // A branch (worktree) site: only the database EnvKit created for it, by name.
  const ownDatabase = plan?.ownDatabase;
  // A MySQL database on the user's own MySQL ("Use my own MySQL") is kept: not offered.
  const droppable = droppableDatabases(plan);
  const keptOnOwnMysql = plan?.ownMysqlPort !== undefined && databases.some((db) => db.engine === 'mysql');
  const destructive = deleteFiles || dropDatabases;
  const needsTyping = deleteFiles;
  const confirmed = !needsTyping || typed.trim() === name;

  const submit = async () => {
    if (!site || busy || !confirmed) return;
    setBusy(true);
    try {
      let result: SiteDeleteResult | null = null;
      if (destructive) result = await envkit.sitesActions.deleteCompletely(site.name, { deleteFiles, dropDatabases });
      else await envkit.sitesActions.remove(site.name);
      const { tone, text, sticky, snapshots } = removedNotice(site.name, result, t);
      const action = snapshots
        ? { label: t('databases.snapshots.open'), onClick: () => (window.location.hash = `#${snapshots}`) }
        : undefined;
      // A failure stays up: it names what the user has to do. It was not sent to telemetry.
      if (tone === 'error') toast.error(text, { reported: false, sticky, action });
      else toast[tone](text, { action, sticky });
      // Before the page reads everything again, which the dialog has no reason to wait for.
      onClose();
      await onRemoved();
    } catch (err) {
      toast.error(prettifyError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal open={open} onClose={busy ? () => undefined : onClose} title={t('sites.removeDialog.title', { name })}>
      <div className="flex min-w-0 flex-col gap-4">
        <p className="text-sm text-text-secondary">{t('sites.removeDialog.intro')}</p>

        <div className="flex flex-col gap-3 rounded-lg border border-border bg-surface/40 p-3">
          <div className="flex flex-col gap-1.5">
            <Toggle
              checked={deleteFiles}
              disabled={!canDeleteFiles || busy}
              onChange={setDeleteFiles}
              label={t('sites.removeDialog.deleteFiles')}
            />
            <p className="min-w-0 ps-12 text-start font-mono text-xs text-text-muted [overflow-wrap:anywhere]">
              <bdi dir="ltr">{plan?.root ?? site?.root ?? ''}</bdi>
            </p>
            {scanFailed && (
              <div className="flex flex-wrap items-center gap-2 ps-12">
                <Hint className="text-xs text-warning">{t('a11y.siteScanFailed')}</Hint>
                <Button size="sm" variant="outline" disabled={busy} onClick={() => setScanAttempt((n) => n + 1)}>
                  {t('dashboard.retry')}
                </Button>
              </div>
            )}
            {plan && !plan.rootExists && (
              <Hint className="ps-12 text-xs">{t('sites.removeDialog.folderMissing')}</Hint>
            )}
            {plan?.rootExists && plan.rootBlocker && (
              <Hint className="ps-12 text-xs text-warning">
                {plan.rootUsedBy
                  ? t('sites.removeDialog.folderInUse', { site: plan.rootUsedBy.name, name })
                  : t('sites.removeDialog.folderProtected')}
              </Hint>
            )}
          </div>

          <div className="flex flex-col gap-1.5">
            <Toggle
              checked={dropDatabases}
              disabled={droppable.length === 0 || busy}
              onChange={setDropDatabases}
              label={
                ownDatabase ? (
                  <Trans
                    i18nKey="sites.removeDialog.dropOwnDatabase"
                    values={{ name: ownDatabase.name }}
                    components={{ mono: <span className="font-mono" dir="ltr" /> }}
                  />
                ) : (
                  t('sites.removeDialog.dropDatabases')
                )
              }
            />
            {ownDatabase ? (
              <Hint className="ps-12 text-xs">{t('sites.removeDialog.ownDatabaseHint')}</Hint>
            ) : plan?.sharesParentDatabase ? (
              <Hint className="ps-12 text-xs">{t('sites.removeDialog.sharesParentDatabase')}</Hint>
            ) : databases.length > 0 ? (
              <ul className="flex flex-wrap gap-1.5 ps-12">
                {databases.map((db) => (
                  <li
                    key={`${db.engine}:${db.name}`}
                    className="rounded-md border border-border bg-background/60 px-2 py-0.5 font-mono text-xs text-foreground"
                    dir="ltr"
                  >
                    {db.name}
                    <span className="ms-1.5 text-text-muted">{db.engine === 'mysql' ? 'MySQL' : 'PostgreSQL'}</span>
                  </li>
                ))}
              </ul>
            ) : scanFailed ? null : (
              <Hint className="ps-12 text-xs">
                {plan ? t('sites.removeDialog.noDatabases') : t('sites.removeDialog.scanning')}
              </Hint>
            )}
            {droppable.length > 0 && <Hint className="ps-12 text-xs">{t('databases.dropSnapshot.siteHint')}</Hint>}
            {busy && dropDatabases && droppable.length > 0 && <TakingSnapshot />}
            {keptOnOwnMysql && (
              <Hint className="ps-12 text-xs">{t('sites.removeDialog.keptOnOwnMysql', { port: plan?.ownMysqlPort })}</Hint>
            )}
          </div>
        </div>

        {destructive && (
          <Callout tone="danger" title={t('sites.removeDialog.irreversible')}>
            {needsTyping && (
              <div className="flex flex-col gap-1.5 text-sm text-text-secondary">
                <NameToType id="remove-site-name" name={name} text={(slot) => t('sites.removeDialog.typeToConfirm', { name: slot })} />
                <Input
                  aria-labelledby="remove-site-name"
                  autoFocus
                  value={typed}
                  onChange={(e) => setTyped(e.target.value)}
                  spellCheck={false}
                  autoComplete="off"
                  aria-invalid={typed !== '' && !confirmed}
                  placeholder={name}
                  dir="ltr"
                />
              </div>
            )}
          </Callout>
        )}

        <div className="flex flex-wrap items-center justify-end gap-2">
          <Button variant="ghost" disabled={busy} onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button variant="danger" busy={busy} disabled={!confirmed} onClick={() => void submit()}>
            {destructive ? t('sites.removeDialog.deleteButton') : t('sites.removeDialog.removeButton')}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
