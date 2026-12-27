import { useTranslation } from 'react-i18next';
import { Button, Callout, Field, Hint, Input, NewDot, Section, StatusPill, Toggle } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { useDirtyFlag } from '@/lib/dirty-guard';
import { envkit } from '@/lib/envkit';
import { workerFieldsPatch, workerTogglePatch, type WorkerPatch } from '@/lib/frankenphp-worker-patch';
import { useSavedDraft } from '@/lib/saved-draft';
import { useSeenFeature } from '@/lib/seen-feature';
import type { SiteDetail } from '@/lib/types';

const DEFAULT_FILE = 'public/index.php';
const OCTANE_FILE = 'vendor/laravel/octane/bin/frankenphp-worker.php';

/**
 * FrankenPHP worker mode for a PHP site (engine/frankenphp-worker.ts). Saved whatever
 * the web server is; the badge says whether it's serving that way right now.
 */
export function FrankenphpWorkerSection({
  name,
  detail,
  isLaravel,
  onSaved,
}: {
  name: string;
  detail: SiteDetail;
  isLaravel: boolean;
  onSaved: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const fresh = useSeenFeature('feat-site-frankenphp-worker');
  const saved = detail.frankenphpWorker ?? null;
  const enabled = saved?.enabled === true;
  const [file, setFile, fileStored] = useSavedDraft(saved?.file ?? '');
  const [threads, setThreads, threadsStored] = useSavedDraft(saved?.num ? String(saved.num) : '');
  const dirty = file.trim() !== (saved?.file ?? '') || threads.trim() !== (saved?.num ? String(saved.num) : '');
  const stored = useDirtyFlag(dirty, undefined, JSON.stringify([file, threads]));

  const save = (patch: WorkerPatch, successKey: string) =>
    runAction({
      key: `frankenphp-worker-${name}`,
      label: t('siteDetail.frankenphpWorker.title'),
      successMessage: t(successKey),
      global: true,
      run: async () => {
        fresh.markSeen();
        try {
          await envkit.sitesActions.setFrankenphpWorker(name, patch);
        } catch (e) {
          // A worker that didn't boot is saved all the same: the badge and the reason follow.
          await onSaved();
          throw e;
        }
        if ('file' in patch) {
          stored();
          fileStored();
          threadsStored();
        }
        await onSaved();
      },
    });

  const saveFields = () => save(workerFieldsPatch(file, threads), 'siteDetail.frankenphpWorker.saved');

  const error = detail.frankenphpWorkerError ?? null;

  const badge = !enabled ? (
    <StatusPill state="muted">{t('siteDetail.frankenphpWorker.classic')}</StatusPill>
  ) : error ? (
    <StatusPill state="error">{t('siteDetail.frankenphpWorker.failed')}</StatusPill>
  ) : detail.frankenphpWorkerActive ? (
    <StatusPill state="running">{t('siteDetail.frankenphpWorker.active')}</StatusPill>
  ) : (
    <StatusPill state="starting">{t('siteDetail.frankenphpWorker.pending')}</StatusPill>
  );

  return (
    <Section
      title={
        <span className="flex items-center gap-2">
          <Icon name="rocket" size={15} />
          <span>{t('siteDetail.frankenphpWorker.title')}</span>
          {!fresh.seen && <NewDot title={t('nav.newFeature')} />}
          {badge}
        </span>
      }
      actions={
        <Toggle
          label={<span className="sr-only">{t('siteDetail.frankenphpWorker.toggle')}</span>}
          checked={enabled}
          onChange={(v) =>
            void save(
              workerTogglePatch(v, file, threads),
              v ? 'siteDetail.frankenphpWorker.enabled' : 'siteDetail.frankenphpWorker.disabled',
            )
          }
        />
      }
    >
      <div className="flex flex-col gap-3">
        <Hint>{t(isLaravel ? 'siteDetail.frankenphpWorker.hintLaravel' : 'siteDetail.frankenphpWorker.hint')}</Hint>
        {error && <Callout tone="danger" role="alert">{error}</Callout>}
        {enabled && !detail.frankenphpActive && (
          <Hint className="text-text-muted">{t('siteDetail.frankenphpWorker.notActiveNote')}</Hint>
        )}
        <div className="flex flex-wrap items-end gap-3">
          <div className="min-w-[16rem] flex-1">
            <Field label={t('siteDetail.frankenphpWorker.file')}>
              <Input
                controlSize="sm"
                value={file}
                placeholder={isLaravel ? OCTANE_FILE : DEFAULT_FILE}
                onChange={(e) => setFile(e.target.value)}
                className="font-mono"
              />
            </Field>
          </div>
          <div className="w-32">
            <Field label={t('siteDetail.frankenphpWorker.threads')}>
              <Input
                controlSize="sm"
                type="number"
                min={1}
                max={256}
                value={threads}
                placeholder="2"
                onChange={(e) => setThreads(e.target.value)}
              />
            </Field>
          </div>
          <Button size="sm" disabled={!dirty} onClick={() => void saveFields()}>
            {t('siteDetail.frankenphpWorker.save')}
          </Button>
        </div>
        <Hint className="text-xs text-text-muted">{t('siteDetail.frankenphpWorker.watchNote')}</Hint>
      </div>
    </Section>
  );
}
