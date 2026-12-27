import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Callout, Field, Hint, Input, ProgressBar, Spinner, Toggle } from '@/components/ui/primitives';
import { Modal } from '@/components/ui/Modal';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';
import { prettifyError } from '@/lib/pretty-error';
import { formatBytes } from '@/lib/site-usage';
import { cloneFormView } from '@/lib/site-clone-view';
import type { SiteClonePlan, SiteCloneResult } from '@shared/site-clone';

/**
 * Sites → ⋯ → Duplicate… and Site → ⋯ → Duplicate…: a copy of a site with its own folder,
 * database and address (envkit-core site_clone.rs). The plan comes from `sites.clonePlan`
 * and is asked again (debounced) while the name or database changes, so the address, the
 * folder and anything in the way are always the engine's own answer.
 */
export function CloneSiteModal({
  site,
  onClose,
  onCloned,
}: {
  /** Null = closed. */
  site: { name: string } | null;
  onClose: () => void;
  onCloned?: (result: SiteCloneResult) => void | Promise<void>;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const api = envkit.siteClone;
  const [plan, setPlan] = useState<SiteClonePlan | null>(null);
  const [planFailed, setPlanFailed] = useState(false);
  const [newName, setNewName] = useState('');
  const [dbName, setDbName] = useState('');
  // The database name follows the copy's name until the user types one.
  const [dbEdited, setDbEdited] = useState(false);
  const [skipUploads, setSkipUploads] = useState(false);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<{ message: string; percent?: number } | null>(null);
  const asked = useRef(0);

  const siteName = site?.name ?? null;

  // A fresh plan (and suggestions) each time the dialog opens.
  useEffect(() => {
    if (siteName === null || !api) return;
    setPlan(null);
    setPlanFailed(false);
    setNewName('');
    setDbName('');
    setDbEdited(false);
    setSkipUploads(false);
    setProgress(null);
    const ask = ++asked.current;
    api
      .plan(siteName)
      .then((p) => {
        if (ask !== asked.current) return;
        setPlan(p);
        setNewName(p.newName);
        setDbName(p.database?.target ?? '');
      })
      .catch(() => {
        if (ask === asked.current) setPlanFailed(true);
      });
  }, [siteName, api]);

  // The name or database changed: ask again after a pause.
  useEffect(() => {
    if (siteName === null || !api || !plan || busy) return;
    const name = newName.trim();
    if (!name || (name === plan.newName && (!dbEdited || dbName.trim() === (plan.database?.target ?? '')))) return;
    const timer = setTimeout(() => {
      const ask = ++asked.current;
      api
        .plan(siteName, { newName: name, dbName: dbEdited ? dbName.trim() || undefined : undefined })
        .then((p) => {
          if (ask !== asked.current) return;
          setPlan(p);
          if (!dbEdited) setDbName(p.database?.target ?? '');
        })
        .catch(() => undefined);
    }, 300);
    return () => clearTimeout(timer);
  }, [siteName, api, plan, newName, dbName, dbEdited, busy]);

  const open = site !== null;
  const blockers = plan?.blockers ?? [];
  const view = cloneFormView(plan, { newName, dbName, skipUploads });
  const canSubmit = Boolean(api) && view.canSubmit;

  const submit = async () => {
    if (!site || !api || !plan || busy || !canSubmit) return;
    setBusy(true);
    setProgress({ message: t('sites.cloneDialog.working') });
    const off = api.onProgress((p) => {
      if (p.site === site.name) setProgress((prev) => ({ message: p.message, percent: p.percent ?? prev?.percent }));
    });
    try {
      const result = await api.clone({
        name: site.name,
        newName: newName.trim(),
        dbName: plan.database ? dbName.trim() : undefined,
        skipUploads: view.showSkipUploads && skipUploads,
      });
      toast.success(t('sites.cloneDialog.done', { name: result.name }));
      await onCloned?.(result);
      onClose();
    } catch (err) {
      toast.error(prettifyError(err));
    } finally {
      off();
      setBusy(false);
      setProgress(null);
    }
  };

  return (
    <Modal open={open} onClose={busy ? () => undefined : onClose} title={t('sites.cloneDialog.title', { name: site?.name ?? '' })}>
      <div className="flex min-w-0 flex-col gap-4">
        <p className="text-sm text-text-secondary">{t('sites.cloneDialog.intro')}</p>

        {!plan && !planFailed && (
          <div className="flex items-center gap-2 text-sm text-text-secondary">
            <Spinner />
            {t('sites.cloneDialog.loading')}
          </div>
        )}
        {planFailed && <Hint className="text-xs text-warning">{t('sites.cloneDialog.planFailed')}</Hint>}

        {plan && (
          <>
            <Field label={t('sites.cloneDialog.name')}>
              <Input
                autoFocus
                value={newName}
                disabled={busy}
                onChange={(e) => setNewName(e.target.value)}
                spellCheck={false}
                autoComplete="off"
                dir="ltr"
              />
            </Field>

            <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1.5 text-sm">
              <dt className="text-text-secondary">{t('sites.cloneDialog.address')}</dt>
              <dd className="min-w-0 truncate font-mono text-foreground" dir="ltr" data-testid="clone-url">
                {plan.newUrl}
              </dd>
              <dt className="text-text-secondary">{t('sites.cloneDialog.folder')}</dt>
              <dd className="min-w-0 font-mono text-xs text-text-muted [overflow-wrap:anywhere]" dir="ltr">
                {plan.targetRoot}
              </dd>
              <dt className="text-text-secondary">{t('sites.cloneDialog.size')}</dt>
              <dd className="text-text-muted">
                {t('sites.cloneDialog.sizeValue', { size: formatBytes(view.copySize), files: plan.files })}
              </dd>
            </dl>

            {plan.database && (
              <Field label={t('sites.cloneDialog.database')}>
                <Input
                  value={dbName}
                  disabled={busy}
                  onChange={(e) => {
                    setDbEdited(true);
                    setDbName(e.target.value);
                  }}
                  spellCheck={false}
                  autoComplete="off"
                  dir="ltr"
                />
                <Hint className="text-xs">{t('sites.cloneDialog.databaseFrom', { name: plan.database.source })}</Hint>
              </Field>
            )}
            {plan.databaseNote && <Hint className="text-xs">{plan.databaseNote}</Hint>}

            {view.showSkipUploads && (
              <div className="flex flex-col gap-1.5">
                <Toggle checked={skipUploads} disabled={busy} onChange={setSkipUploads} label={t('sites.cloneDialog.skipUploads')} />
                <Hint className="ps-12 text-xs">{t('sites.cloneDialog.skipUploadsHint', { size: formatBytes(plan.uploadsSize) })}</Hint>
              </div>
            )}
            {plan.searchReplace && (
              <Hint className="text-xs">{t('sites.cloneDialog.searchReplace', { old: plan.oldUrl })}</Hint>
            )}

            {blockers.length > 0 && (
              <Callout tone="warning" title={t('sites.cloneDialog.blocked')}>
                <ul className="flex list-disc flex-col gap-1 ps-4">
                  {blockers.map((b) => (
                    <li key={b}>{b}</li>
                  ))}
                </ul>
              </Callout>
            )}
          </>
        )}

        {progress && (
          <div className="flex flex-col gap-1.5" aria-live="polite">
            <ProgressBar percent={progress.percent} indeterminate={progress.percent === undefined} />
            <p className="truncate text-xs text-text-secondary">{progress.message}</p>
          </div>
        )}

        <div className="flex flex-wrap items-center justify-end gap-2">
          <Button variant="ghost" disabled={busy} onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button variant="primary" busy={busy} disabled={!canSubmit} onClick={() => void submit()}>
            {t('sites.cloneDialog.submit')}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
