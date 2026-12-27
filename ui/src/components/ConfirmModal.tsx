import { useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, type ButtonVariant } from '@/components/ui/primitives';
import { Modal } from '@/components/ui/Modal';

/**
 * A yes/no confirmation on top of Modal for destructive or irreversible actions.
 * Confirming closes the dialog first, then runs `onConfirm` (which usually goes
 * through runAction, so progress and errors surface as toasts). With
 * `awaitConfirm` the dialog stays open with a busy button until the promise
 * settles and the caller closes it (the database browsers' delete key/document).
 * `altLabel` adds a second action between Cancel and the confirm button (`onAlt`), for a
 * question with two ways forward (a MySQL switch: with the old databases or without).
 */
export function ConfirmModal({
  open,
  onClose,
  onConfirm,
  title,
  message,
  confirmLabel,
  variant = 'danger',
  awaitConfirm = false,
  altLabel,
  onAlt,
  noCancel = false,
}: {
  open: boolean;
  onClose: () => void;
  onConfirm: () => void | Promise<void>;
  title: string;
  message: ReactNode;
  confirmLabel: string;
  variant?: ButtonVariant;
  awaitConfirm?: boolean;
  altLabel?: string;
  onAlt?: () => void;
  /** Something to read, not a question: one button only. */
  noCancel?: boolean;
}) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);
  const confirm = async () => {
    if (!awaitConfirm) {
      onClose();
      void onConfirm();
      return;
    }
    setBusy(true);
    try {
      await onConfirm();
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal open={open} onClose={busy ? () => {} : onClose} title={title}>
      <p className="mb-4 text-sm break-words text-text-secondary">{message}</p>
      {/* Wraps: three buttons with long labels (a MariaDB switch: Cancel, "Switch without them",
          "Copy databases and switch") are wider than the dialog and spilled out of it (#222). */}
      <div className="flex flex-wrap justify-end gap-2">
        {/* The default (focused) button: Cancel for a destructive question, the action otherwise.
            Without one, focus sat on the dialog's × and Enter closed it. */}
        {!noCancel && (
          <Button variant="ghost" onClick={onClose} disabled={busy} autoFocus={variant === 'danger'}>
            {t('common.cancel')}
          </Button>
        )}
        {altLabel && onAlt && (
          <Button
            variant="outline"
            disabled={busy}
            onClick={() => {
              onClose();
              onAlt();
            }}
          >
            {altLabel}
          </Button>
        )}
        <Button variant={variant} busy={busy} onClick={() => void confirm()} autoFocus={variant !== 'danger'}>
          {confirmLabel}
        </Button>
      </div>
    </Modal>
  );
}
