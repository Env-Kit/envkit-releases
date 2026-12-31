import { useCallback, useEffect, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import { Badge, Button, Empty, Hint, NewDot, ProgressBar, Section } from '@/components/ui/primitives';
import { Dropdown, type DropdownOption } from '@/components/ui/Dropdown';
import { Modal } from '@/components/ui/Modal';
import { ConfirmModal } from '@/components/ConfirmModal';
import { ActionBar } from '@/components/ui/ActionBar';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { formatBytes, formatWhen } from '@/lib/format';
import { useToast } from '@/lib/toast';
import { errorMessage } from '@/lib/error-text';
import { isolate, ltr, ltrList } from '@/lib/bidi';
import { useSeenFeature } from '@/lib/seen-feature';
import { runtimeStatus, useStore } from '@/lib/store';
import type {
  SiteBackupDatabaseChoice,
  SiteBackupDatabaseInfo,
  SiteBackupDatabaseRef,
  SiteBackupListItem,
} from '../../../../shared/ipc';
import { AutoBackup } from './AutoBackup';

const NO_DB = '__none';
const dbKey = (d: SiteBackupDatabaseRef) => `${d.engine}:${d.name}`;

/**
 * "Database to include". A database the project's config names by key (DB_CONNECTION +
 * DB_DATABASE, Bedrock, wp-config.php) is shown and always wins. One named only by DATABASE_URL
 * (a stock Symfony / Prisma .env names one that may not exist here) is preselected in a dropdown
 * that can switch it to another database or to None. With nothing named, a choice is saved for
 * the site from the running servers' databases.
 */
function BackupDatabasePicker({ name, busy }: { name: string; busy: boolean }) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { status } = useStore();
  const { seen, markSeen } = useSeenFeature('feat-site-backup-db-choice');
  const [info, setInfo] = useState<SiteBackupDatabaseInfo | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);

  // The lists come from the running servers: read again when one starts or stops (the store's
  // live status, no poll of its own) and when the window comes back.
  const servers = `${runtimeStatus(status, 'mariadb').state}|${runtimeStatus(status, 'postgres').state}`;
  const [focusTick, setFocusTick] = useState(0);
  useEffect(() => {
    const again = () => {
      if (!document.hidden) setFocusTick((n) => n + 1);
    };
    window.addEventListener('focus', again);
    document.addEventListener('visibilitychange', again);
    return () => {
      window.removeEventListener('focus', again);
      document.removeEventListener('visibilitychange', again);
    };
  }, []);

  useEffect(() => {
    let live = true;
    envkit.backup
      .database(name)
      .then((v) => {
        if (!live) return;
        setInfo(v);
        setLoadError(null);
      })
      .catch((e: unknown) => {
        if (live) setLoadError(errorMessage(e));
      });
    return () => {
      live = false;
    };
  }, [name, servers, focusTick]);

  const engineLabel = (engine: SiteBackupDatabaseRef['engine']) =>
    engine === 'postgres' ? t('siteDetail.backups.dbEnginePostgres') : t('siteDetail.backups.dbEngineMysql');

  if (loadError) {
    return <p className="mt-3 text-xs text-muted-foreground">{t('siteDetail.backups.dbLoadFailed', { reason: ltr(loadError) })}</p>;
  }
  if (!info) return null;

  const detected = info.detected;
  if (detected && !detected.url) {
    return (
      <p className="mt-3 text-sm text-muted-foreground">
        <Trans
          i18nKey="siteDetail.backups.dbDetected"
          values={{ name: detected.name, engine: engineLabel(detected.engine), source: detected.source }}
          components={{ ltr: <bdi dir="ltr" /> }}
        />
      </p>
    );
  }

  // Listed: the running servers' databases, the saved choice (its server may be stopped) and
  // the DATABASE_URL one (it may not exist here: then the backup leaves it out).
  const refs = [...info.available];
  for (const extra of [info.chosen, detected]) {
    if (extra && !refs.some((r) => dbKey(r) === dbKey(extra))) refs.unshift({ engine: extra.engine, name: extra.name });
  }
  const options: DropdownOption[] = [
    { value: NO_DB, label: t('siteDetail.backups.dbNone') },
    ...refs
      .slice()
      .sort((a, b) => a.engine.localeCompare(b.engine) || a.name.localeCompare(b.name))
      .map((r) => ({ value: dbKey(r), label: r.name, group: engineLabel(r.engine), dir: 'ltr' as const })),
  ];

  // What the dropdown shows: the saved choice, "none", else the DATABASE_URL database.
  const current = info.chosen ? dbKey(info.chosen) : info.chosenNone || !detected ? NO_DB : dbKey(detected);
  const choose = (value: string) => {
    markSeen();
    if (value === current) return;
    const picked = value === NO_DB ? null : (refs.find((r) => dbKey(r) === value) ?? null);
    // Back to the DATABASE_URL database (or to None with no URL): clear the saved choice, so
    // sites.json stays as it was for anyone who never picked one.
    const save: SiteBackupDatabaseChoice =
      picked === null ? (detected ? 'none' : null) : detected && dbKey(picked) === dbKey(detected) ? null : picked;
    void runAction({
      key: `backup-db-${name}`,
      label: t('siteDetail.backups.dbLabel'),
      successToast: false,
      run: async () => {
        setInfo(await envkit.backup.setDatabase(name, save));
      },
    });
  };

  const noServer = !info.running.mysql && !info.running.postgres;
  // The DATABASE_URL database is what the backup includes, and its running server doesn't have it.
  const urlMissing =
    detected &&
    info.effective?.from === 'detected' &&
    info.running[detected.engine] &&
    !info.available.some((r) => dbKey(r) === dbKey(detected));
  return (
    <div className="mt-3 flex flex-col gap-1.5">
      <div className="flex flex-wrap items-center gap-2 text-sm">
        <span className="inline-flex items-center gap-1.5 text-text-secondary">
          {t('siteDetail.backups.dbLabel')}
          {!seen && <NewDot title={t('nav.newFeature')} />}
        </span>
        <Dropdown
          controlSize="sm"
          className="w-64"
          value={current}
          options={options}
          ariaLabel={t('siteDetail.backups.dbLabel')}
          disabled={busy}
          onChange={choose}
        />
      </div>
      <p className="text-xs text-muted-foreground">
        {detected ? (
          <Trans i18nKey="siteDetail.backups.dbUrlHint" values={{ source: detected.source }} components={{ ltr: <bdi dir="ltr" /> }} />
        ) : info.chosen ? (
          t('siteDetail.backups.dbChosenHint')
        ) : (
          t('siteDetail.backups.dbPickHint')
        )}
        {urlMissing && (
          <>
            {' '}
            <Trans
              i18nKey="siteDetail.backups.dbUrlMissing"
              values={{ name: detected.name, engine: engineLabel(detected.engine) }}
              components={{ ltr: <bdi dir="ltr" /> }}
            />
          </>
        )}
        {noServer && ` ${t('siteDetail.backups.dbNoServer')}`}
      </p>
    </div>
  );
}

export function BackupsSection({ name }: { name: string }) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const toast = useToast();
  const [items, setItems] = useState<SiteBackupListItem[]>([]);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<{ percent?: number; message?: string } | null>(null);
  const [restoreTarget, setRestoreTarget] = useState<SiteBackupListItem | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<SiteBackupListItem | null>(null);

  // Why the list could not be read: a failed listing is not "no backups".
  const [listError, setListError] = useState<string | null>(null);

  const reload = useCallback(async () => {
    const list = await envkit.backup.list(name);
    setItems(list);
    setListError(null);
  }, [name]);

  const loadList = useCallback(() => {
    reload().catch((e: unknown) => setListError(errorMessage(e)));
  }, [reload]);

  useEffect(() => {
    loadList();
  }, [loadList]);

  useEffect(() => {
    const off = envkit.backup.onProgress((ev) => {
      if (ev.site !== name) return;
      setProgress({ percent: ev.percent, message: ev.message });
    });
    return off;
  }, [name]);

  // An automatic backup came, or old ones went.
  useEffect(
    () =>
      envkit.backup.onScheduleChanged((ev) => {
        if (!ev.site || ev.site === name) loadList();
      }),
    [name, loadList],
  );

  const createBackup = async (chooseFolder: boolean) => {
    // The folder is picked BEFORE the action starts: a cancelled dialog is not a finished backup
    // (no "completed" toast, no progress line while the dialog is open).
    let destDir: string | undefined;
    if (chooseFolder) {
      let picked: string | null | undefined;
      try {
        picked = await envkit.dialog.pickDirectory();
      } catch (e) {
        toast.error(errorMessage(e));
        return;
      }
      if (!picked) return;
      destDir = picked;
    }
    await runAction({
      key: `backup-create-${name}`,
      label: t('siteDetail.backups.create'),
      run: async () => {
        setBusy(true);
        setProgress({ percent: 0, message: t('siteDetail.backups.starting') });
        try {
          const made = await envkit.backup.create(name, destDir ? { destDir } : undefined);
          // What could not be archived (links to folders, unreadable folders) is said, not hidden.
          // A DATABASE_URL database EnvKit doesn't have is left out of the backup with its reason.
          const dbLeftOut = made?.databasesLeftOut ?? [];
          for (const reason of dbLeftOut) toast.warning(t('siteDetail.backups.dbLeftOut', { reason: ltr(reason) }));
          const files = (made?.leftOut ?? []).filter((p) => !dbLeftOut.includes(p));
          if (files.length) toast.warning(t('siteDetail.backups.leftOut', { list: ltrList(files) }));
          await reload();
        } finally {
          setBusy(false);
          setProgress(null);
        }
      },
    });
  };

  const doRestore = () => {
    if (!restoreTarget) return;
    const target = restoreTarget;
    setRestoreTarget(null);
    void runAction({
      key: `backup-restore-${name}`,
      label: t('siteDetail.backups.restore'),
      successToast: false,
      run: async () => {
        setBusy(true);
        setProgress({ percent: 0, message: t('siteDetail.backups.restoring') });
        try {
          const result = await envkit.backup.restore(name, target.path, {
            files: true,
            databases: true,
          });
          await reload();
          const done = result.preRestorePath
            ? t('siteDetail.backups.restoreDoneWithCopy', { path: ltr(result.preRestorePath) })
            : t('siteDetail.backups.restoreDone');
          const copies = result.databaseCopies ?? [];
          toast.success(
            copies.length > 0
              ? `${done} ${t('siteDetail.backups.databaseCopies', { list: ltrList(copies.map((c) => (c.listed ? c.database : `${c.database} (${c.path})`))) })}`
              : done,
          );
        } finally {
          setBusy(false);
          setProgress(null);
        }
      },
    });
  };

  const removeBackup = (item: SiteBackupListItem) =>
    runAction({
      key: `backup-remove-${item.path}`,
      label: t('siteDetail.backups.delete'),
      run: async () => {
        try {
          await envkit.backup.remove(item.path);
        } finally {
          // Also when the zip was already gone (deleted outside EnvKit): drop the stale row.
          await reload();
        }
      },
    });

  return (
    <>
      <Section title={t('siteDetail.backups.title')}>
        <ActionBar
          label={t('siteDetail.backups.title')}
          className="mb-3"
          items={[
            {
              id: 'create',
              label: t('siteDetail.backups.create'),
              icon: 'download',
              variant: 'primary',
              priority: 3,
              disabled: busy,
              onSelect: () => void createBackup(false),
            },
            {
              id: 'createElsewhere',
              label: t('siteDetail.backups.createElsewhere'),
              icon: 'download',
              priority: 1,
              disabled: busy,
              onSelect: () => void createBackup(true),
            },
            {
              id: 'openFolder',
              label: t('siteDetail.backups.openFolder'),
              icon: 'folder',
              priority: 2,
              disabled: busy,
              onSelect: () =>
                void runAction({
                  key: `backup-folder-${name}`,
                  successToast: false,
                  run: () => envkit.backup.openFolder(name),
                }),
            },
          ]}
        />
        <Hint>{t('siteDetail.backups.hint')}</Hint>
        <BackupDatabasePicker name={name} busy={busy} />
        <AutoBackup key={name} name={name} />

        {progress && (
          <div className="mt-3 flex flex-col gap-1.5">
            <ProgressBar
              percent={progress.percent}
              indeterminate={progress.percent == null}
            />
            {progress.message && (
              <p className="text-xs text-muted-foreground">{progress.message}</p>
            )}
          </div>
        )}

        {listError ? (
          <Empty
            tone="danger"
            className="mt-3"
            action={
              <Button size="sm" variant="outline" onClick={loadList}>
                {t('common.retry')}
              </Button>
            }
          >
            {t('siteDetail.backups.listFailed', { reason: ltr(listError) })}
          </Empty>
        ) : items.length === 0 ? (
          <p className="mt-3 text-sm text-muted-foreground">{t('siteDetail.backups.empty')}</p>
        ) : (
          <ul className="mt-3 flex flex-col divide-y divide-border/60">
            {items.map((item) => (
              <li
                key={item.path}
                className="flex items-center justify-between gap-2 px-1 py-2"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm font-medium text-foreground">
                    <bdi className="truncate">{formatWhen(item.createdAt)}</bdi>
                    {item.automatic && <Badge tone="muted" count className="shrink-0">{t('siteDetail.backups.auto.badge')}</Badge>}
                    {item.incomplete && <Badge tone="warning" count className="shrink-0">{t('siteDetail.backups.auto.noDatabase')}</Badge>}
                  </div>
                  <div className="truncate text-xs text-muted-foreground">
                    <bdi dir="ltr">{formatBytes(item.size)}</bdi>
                    {item.databases.length > 0
                      ? ` · ${t('siteDetail.backups.dbsIncluded', {
                          list: ltrList(item.databases.map((d) => d.name)),
                        })}`
                      : ` · ${t('siteDetail.backups.filesOnly')}`}
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={busy}
                    onClick={() => setRestoreTarget(item)}
                  >
                    <Icon name="upload" size={13} />
                    {t('siteDetail.backups.restore')}
                  </Button>
                  <Button
                    size="sm"
                    variant="danger"
                    disabled={busy}
                    onClick={() => setDeleteTarget(item)}
                  >
                    <Icon name="clear" size={13} />
                    {t('siteDetail.backups.delete')}
                  </Button>
                </div>
              </li>
            ))}
          </ul>
        )}
      </Section>

      <Modal
        open={!!restoreTarget}
        onClose={() => setRestoreTarget(null)}
        title={t('siteDetail.backups.restoreTitle')}
      >
        <p className="mb-4 text-sm text-muted-foreground">
          {t('siteDetail.backups.restoreConfirm')}
        </p>
        <div className="flex flex-wrap justify-end gap-2">
          <Button variant="ghost" onClick={() => setRestoreTarget(null)}>
            {t('siteDetail.backups.cancel')}
          </Button>
          <Button variant="primary" onClick={doRestore}>{t('siteDetail.backups.restore')}</Button>
        </div>
      </Modal>

      <ConfirmModal
        open={!!deleteTarget}
        onClose={() => setDeleteTarget(null)}
        onConfirm={() => {
          if (deleteTarget) void removeBackup(deleteTarget);
        }}
        title={t('confirm.backupDeleteTitle')}
        message={t('confirm.backupDeleteBody', {
          when: deleteTarget ? isolate(formatWhen(deleteTarget.createdAt)) : '',
        })}
        confirmLabel={t('siteDetail.backups.delete')}
      />
    </>
  );
}
