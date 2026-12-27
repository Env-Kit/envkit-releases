import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Modal } from '@/components/ui/Modal';
import { Button } from '@/components/ui/primitives';
import { TakingSnapshot } from '@/components/TakingSnapshot';
import { canSnapshot, SnapshotFirst } from './SnapshotFirst';

/** In-app confirm for dropping a database (replaces window.confirm). */
export function DropDatabaseModal({
  name,
  engine,
  engineLabel,
  onCancel,
  onConfirm,
}: {
  /** The database to drop; null keeps the dialog closed. */
  name: string | null;
  engine: string;
  engineLabel: string;
  onCancel: () => void;
  onConfirm: (name: string, snapshotFirst: boolean) => Promise<unknown>;
}) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);
  const [snapshot, setSnapshot] = useState(true);
  // Unticking it is for this one drop, never for the next.
  useEffect(() => {
    if (name) setSnapshot(true);
  }, [name]);
  // Keep the last name so the closing animation still has content to show.
  const last = useRef(name);
  if (name) last.current = name;
  const current = name ?? last.current ?? '';

  const confirm = async () => {
    setBusy(true);
    try {
      await onConfirm(current, snapshot && canSnapshot(engine));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal open={name !== null} onClose={busy ? () => {} : onCancel} title={t('databases.dropTitle')} guardChanges={false}>
      <div className="flex flex-col gap-4">
        <p className="text-sm text-text-secondary">
          {t('databases.dropConfirm', { name: current, engine: engineLabel })}
        </p>
        <SnapshotFirst engine={engine} checked={snapshot} onChange={setSnapshot} disabled={busy} />
        {busy && snapshot && canSnapshot(engine) && <TakingSnapshot />}
        <div className="flex flex-wrap justify-end gap-2">
          <Button size="sm" variant="ghost" onClick={onCancel} disabled={busy} autoFocus>
            {t('common.cancel')}
          </Button>
          <Button size="sm" variant="danger" busy={busy} onClick={() => void confirm()}>
            {t('databases.drop')}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
