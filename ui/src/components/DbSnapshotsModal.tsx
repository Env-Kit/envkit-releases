import { useCallback, useEffect, useRef, useState } from 'react';
import { Skeleton, SkeletonGroup } from '@/components/ui/Skeleton';
import { useTranslation } from 'react-i18next';
import { Button, Callout, Empty, ProgressBar, Toggle } from '@/components/ui/primitives';
import { Modal } from '@/components/ui/Modal';
import { ConfirmModal } from '@/components/ConfirmModal';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { ltr } from '@/lib/bidi';
import { envkit } from '@/lib/envkit';
import { formatBytes, formatWhen } from '@/lib/format';
import { useToast } from '@/lib/toast';
import type { DbEngine, DbEngineDetails, DbSnapshotInfo } from '@shared/ipc';

/** The database (and server card) the Snapshots dialog was opened for. */
export interface DbSnapshotsTarget {
  engine: DbEngine;
  /** Extra MySQL/MariaDB version (#105); absent for the engine's main server. */
  instance?: string;
  /** The card's engine label ("MySQL / MariaDB", "PostgreSQL"). */
  label: string;
  database: string;
}

type Busy = 'take' | 'restore' | 'delete' | null;

/**
 * Per-database snapshots: list, take, restore (a second, explicit step with the
 * safety-snapshot toggle) and delete. Loads the list once on open — no polling.
 * Restore always targets the server of the card it was opened from.
 */
export function DbSnapshotsModal({
  target,
  gone = false,
  onClose,
  onDetails,
}: {
  target: DbSnapshotsTarget | null;
  /** The database was dropped: a restore creates it again, and there is nothing to snapshot. */
  gone?: boolean;
  onClose: () => void;
  onDetails: (details: DbEngineDetails) => void;
}) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const toast = useToast();
  const [items, setItems] = useState<DbSnapshotInfo[]>([]);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState<Busy>(null);
  const [confirm, setConfirm] = useState<DbSnapshotInfo | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<DbSnapshotInfo | null>(null);
  const [keepSafety, setKeepSafety] = useState(true);

  // Keep the last target so the closing animation still has content to show.
  const lastTarget = useRef(target);
  if (target) lastTarget.current = target;
  const current = target ?? lastTarget.current;
  const actionKey = current
    ? `${current.engine}@${current.instance ?? 'main'}-${current.database}`
    : '';

  const reload = useCallback(async (of: DbSnapshotsTarget) => {
    setItems(await envkit.dbSnapshots.list(of.engine, of.database, of.instance));
  }, []);

  useEffect(() => {
    if (!target) return;
    let alive = true;
    setItems([]);
    setConfirm(null);
    setBusy(null);
    setLoading(true);
    envkit.dbSnapshots
      .list(target.engine, target.database, target.instance)
      .then((list) => alive && setItems(list))
      .catch((err: unknown) => alive && toast.error(err instanceof Error ? err.message : String(err)))
      .finally(() => alive && setLoading(false));
    return () => {
      alive = false;
    };
  }, [target, toast]);

  // Escape / scrim click: ignored while an operation runs; backs out of the
  // restore step first, then closes.
  const dismiss = useCallback(() => {
    // The delete prompt stacked on top handles its own Escape.
    if (busy || deleteTarget) return;
    if (confirm) setConfirm(null);
    else onClose();
  }, [busy, confirm, deleteTarget, onClose]);

  if (!current) return null;
  const { engine, instance, label, database } = current;

  const take = () =>
    void runAction({
      key: `db-snapshot-take-${actionKey}`,
      label: t('databases.snapshots.take'),
      startToast: false,
      successToast: false,
      run: async () => {
        setBusy('take');
        try {
          const info = await envkit.dbSnapshots.create(engine, database, instance);
          await reload(current);
          toast.success(t('databases.snapshots.taken', { size: formatBytes(info.size) }));
        } finally {
          setBusy(null);
        }
      },
    });

  const restore = (snapshot: DbSnapshotInfo) =>
    void runAction({
      key: `db-snapshot-restore-${actionKey}`,
      label: t('databases.snapshots.restore'),
      startToast: false,
      successToast: false,
      run: async () => {
        setBusy('restore');
        try {
          const result = await envkit.dbSnapshots.restore(engine, database, snapshot.id, {
            instance,
            safetySnapshot: keepSafety,
          });
          onDetails(result.details);
          setConfirm(null);
          toast.success(
            result.safetySnapshot
              ? t('databases.snapshots.restoreDoneWithSafety', {
                  name: database,
                  id: result.safetySnapshot.id,
                })
              : t('databases.snapshots.restoreDone', { name: database }),
          );
        } catch (err) {
          // A failed import can leave the database dropped: refresh the card's lists.
          void envkit.databases
            .engineDetails(engine, instance)
            .then(onDetails)
            .catch(() => {});
          throw err;
        } finally {
          // The safety snapshot exists even when the import failed.
          await reload(current).catch(() => {});
          setBusy(null);
        }
      },
    });

  const remove = (snapshot: DbSnapshotInfo) =>
    void runAction({
      key: `db-snapshot-delete-${actionKey}-${snapshot.id}`,
      label: t('databases.snapshots.delete'),
      startToast: false,
      successToast: false,
      run: async () => {
        setBusy('delete');
        try {
          await envkit.dbSnapshots.remove(engine, database, snapshot.id, instance);
          await reload(current);
          toast.success(t('databases.snapshots.deleted'));
        } finally {
          setBusy(null);
        }
      },
    });

  const openFolder = () =>
    void runAction({
      key: `db-snapshot-folder-${actionKey}`,
      successToast: false,
      run: () => envkit.dbSnapshots.openFolder(engine, database),
    });

  const disabled = busy !== null;
  // The version it was taken on: after a change of version it is another one than this server's.
  const takenOn = (s: DbSnapshotInfo) =>
    t('databases.snapshots.from', { instance: ltr(s.from ?? s.instance ?? '') || t('databases.snapshots.fromMain') });

  return (
    <>
      <Modal
        open={!!target}
        onClose={dismiss}
        title={t('databases.snapshots.title', { name: database })}
        className="max-w-xl"
      >
        <p className="-mt-3 mb-4 truncate text-xs text-text-muted">
          {label}
          {instance ? <span className="font-mono"> · {instance}</span> : null}
        </p>

        {confirm ? (
          <>
            <Callout tone={gone ? 'info' : 'danger'} title={t('databases.snapshots.restoreTitle')}>
              <p>
                {t(gone ? 'databases.snapshots.restoreGoneBody' : 'databases.snapshots.restoreBody', {
                  name: database,
                  when: formatWhen(confirm.createdAt),
                })}
              </p>
              <p className="mt-1 text-xs">{takenOn(confirm)}</p>
              {!gone && (
                <div className="mt-3">
                  <Toggle
                    label={t('databases.snapshots.keepSafety')}
                    checked={keepSafety}
                    onChange={setKeepSafety}
                    disabled={disabled}
                  />
                </div>
              )}
            </Callout>
            {busy === 'restore' && (
              <div className="mt-3 flex flex-col gap-1.5">
                <ProgressBar indeterminate />
                <p className="text-xs text-text-muted">{t('databases.snapshots.restoring')}</p>
              </div>
            )}
            <div className="mt-4 flex flex-wrap justify-end gap-2">
              <Button disabled={disabled} onClick={() => setConfirm(null)}>
                {t('common.cancel')}
              </Button>
              <Button variant={gone ? 'primary' : 'danger'} busy={busy === 'restore'} onClick={() => restore(confirm)}>
                {t('databases.snapshots.restore')}
              </Button>
            </div>
          </>
        ) : (
          <>
            <div className="mb-3 flex items-center gap-2">
              {!gone && (
                <Button size="sm" variant="primary" busy={busy === 'take'} disabled={disabled} onClick={take}>
                  {busy !== 'take' && <Icon name="plus" size={13} />}
                  {t('databases.snapshots.take')}
                </Button>
              )}
              <Button size="sm" disabled={disabled} onClick={openFolder}>
                <Icon name="folder" size={13} />
                {t('databases.snapshots.openFolder')}
              </Button>
            </div>

            {busy === 'take' && (
              <div className="mb-3 flex flex-col gap-1.5">
                <ProgressBar indeterminate />
                <p className="text-xs text-text-muted">{t('databases.snapshots.taking')}</p>
              </div>
            )}

            {loading ? (
              <SkeletonGroup label={t('common.loading')} className="flex flex-col gap-2">
                <Skeleton className="h-12 rounded-lg" />
                <Skeleton className="h-12 rounded-lg" />
              </SkeletonGroup>
            ) : items.length === 0 ? (
              <Empty>{t('databases.snapshots.empty')}</Empty>
            ) : (
              <ul className="flex max-h-72 flex-col gap-2 overflow-y-auto">
                {items.map((snapshot) => (
                  <li
                    key={snapshot.id}
                    className="flex items-center justify-between gap-2 rounded-lg border border-border/60 bg-surface/60 px-3 py-2"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-sm font-medium text-foreground">
                        {formatWhen(snapshot.createdAt)}
                      </div>
                      <div className="truncate text-xs text-text-muted">
                        <span className="font-mono">{formatBytes(snapshot.size)}</span>
                        {' · '}
                        {takenOn(snapshot)}
                        {snapshot.origin === 'schedule' && <> · {t('databases.scheduled.label')}</>}
                      </div>
                    </div>
                    <div className="flex shrink-0 items-center gap-2">
                      <Button
                        size="sm"
                        disabled={disabled}
                        onClick={() => {
                          setKeepSafety(true);
                          setConfirm(snapshot);
                        }}
                      >
                        <Icon name="upload" size={13} />
                        {t('databases.snapshots.restore')}
                      </Button>
                      <Button
                        size="sm"
                        variant="danger"
                        disabled={disabled}
                        onClick={() => setDeleteTarget(snapshot)}
                      >
                        <Icon name="clear" size={13} />
                        {t('databases.snapshots.delete')}
                      </Button>
                    </div>
                  </li>
                ))}
              </ul>
            )}

            <div className="mt-4 flex justify-end">
              <Button disabled={disabled} onClick={onClose}>
                {t('databases.snapshots.close')}
              </Button>
            </div>
          </>
        )}
      </Modal>
      <ConfirmModal
        open={deleteTarget !== null}
        onClose={() => setDeleteTarget(null)}
        onConfirm={() => {
          if (deleteTarget) remove(deleteTarget);
        }}
        title={t('confirm2.snapshotDeleteTitle')}
        message={t('databases.snapshots.deleteConfirm', {
          when: deleteTarget ? formatWhen(deleteTarget.createdAt) : '',
        })}
        confirmLabel={t('databases.snapshots.delete')}
      />
    </>
  );
}
