import { useEffect, useId, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/primitives';

/**
 * "Discard changes?" asked INSIDE a dialog panel when Escape is pressed after a
 * field changed (see `useBackdropDismiss`). Rendered over the panel rather than
 * as a second stacked Modal, so the two never fight over Escape or focus. The
 * panel must be `relative`, and its own content `inert` while this shows so
 * Tab stays on these two buttons. Not `aria-modal`: Modal's Tab trap treats an
 * aria-modal element as a foreign dialog.
 */
export function DiscardChangesPrompt({
  open,
  onKeep,
  onDiscard,
}: {
  open: boolean;
  onKeep: () => void;
  onDiscard: () => void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const keepRef = useRef<HTMLButtonElement>(null);

  // Keep editing is the safe default (Escape answers it too).
  useEffect(() => {
    if (open) keepRef.current?.focus({ preventScroll: true });
  }, [open]);

  if (!open) return null;
  return (
    <div
      role="alertdialog"
      aria-labelledby={`${id}-title`}
      aria-describedby={`${id}-body`}
      className="absolute inset-0 z-10 flex items-center justify-center bg-scrim p-6"
      onClick={(e) => e.stopPropagation()}
    >
      <div className="w-full max-w-xs rounded-xl border border-border bg-surface-raised p-5 shadow-xl">
        <h4 id={`${id}-title`} className="text-base font-semibold text-foreground">
          {t('common.discardChanges.title')}
        </h4>
        <p id={`${id}-body`} className="mt-1 text-sm text-text-secondary">
          {t('common.discardChanges.body')}
        </p>
        <div className="mt-4 flex flex-wrap justify-end gap-2">
          <Button ref={keepRef} size="sm" variant="ghost" onClick={onKeep}>
            {t('common.discardChanges.keep')}
          </Button>
          <Button size="sm" variant="danger" onClick={onDiscard}>
            {t('common.discardChanges.discard')}
          </Button>
        </div>
      </div>
    </div>
  );
}
