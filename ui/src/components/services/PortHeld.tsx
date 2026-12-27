import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, NewDot } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import type { ServiceRowModel } from '@/lib/dashboard-model';
import { envkit } from '@/lib/envkit';
import type { HeldBy, PortConflict } from '@/lib/port-conflict';
import { prettifyError } from '@/lib/pretty-error';
import { useSeenFeature } from '@/lib/seen-feature';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { rereadPortHolders, usePortHolder } from '@/lib/use-port-holder';

/** Who has the port, in one sentence, and what to do when no button can do it. */
export function PortHeldText({ conflict, holder }: { conflict: PortConflict; holder: HeldBy | null }) {
  const { t } = useTranslation();
  const { port } = conflict;
  const other = holder?.other?.port ?? null;
  // Before the click, not only after it: a project on this server has to follow it to the new port.
  const moveNote = other !== null && !holder?.other?.https && <span className="mt-0.5 block text-xs text-text-secondary">{t('serviceDetail.portHeld.moveNote', { port: other })}</span>;
  if (holder?.closable && holder.app)
    return (
      <>
        {t('serviceDetail.portHeld.held', { app: holder.app, port })}
        {moveNote}
      </>
    );
  const keep = holder?.app && holder.keep && holder.keep !== 'system' && holder.keep !== 'envkit' ? holder.keep : null;
  const why = conflict.system
    ? t('serviceDetail.portHeld.system', { port })
    : keep
      ? `${t('serviceDetail.portHeld.held', { app: holder?.app, port })} ${t(`serviceDetail.portHeld.keep.${keep}`)}`
      : conflict.holder
        ? t('serviceDetail.portHeld.app', { app: conflict.holder, port })
        : t('serviceDetail.portHeld.unknown', { port });
  return (
    <>
      {why}
      {other !== null && ` ${t('serviceDetail.portHeld.orMove', { port: other })}`}
      {moveNote}
    </>
  );
}

/** Use another port (nothing of the user's is closed), or close the program; Start again for when the user freed it (the message stays until a start works). */
export function PortHeldActions({
  holder,
  busy,
  onClose,
  onMove,
  onRetry,
  isNew,
}: {
  holder: HeldBy | null;
  busy: 'close' | 'move' | 'retry' | null;
  onClose: () => void;
  onMove: () => void;
  onRetry: () => void;
  isNew: boolean;
}): ReactNode {
  const { t } = useTranslation();
  const canClose = !!holder?.closable && !!holder.app;
  const other = holder?.other?.port ?? null;
  // Who has the port isn't read yet: the buttons' place, not a lone Try again that then moves.
  if (!holder)
    return (
      <Button size="sm" variant="outline" busy disabled>
        {t('settings.common.checking')}
      </Button>
    );
  return (
    <>
      {other !== null && (
        <Button size="sm" variant="primary" busy={busy === 'move'} disabled={busy !== null} onClick={onMove}>
          {t('serviceDetail.portHeld.use', { port: other })}
          {isNew && <NewDot title={t('nav.newFeature')} />}
        </Button>
      )}
      {canClose && (
        <Button size="sm" variant={other === null ? 'primary' : 'outline'} busy={busy === 'close'} disabled={busy !== null} onClick={onClose}>
          {t('serviceDetail.portHeld.closeStart', { app: holder.app })}
        </Button>
      )}
      <Button size="sm" variant={other === null && !canClose ? 'primary' : 'ghost'} busy={busy === 'retry'} disabled={busy !== null} onClick={onRetry}>
        {t('serviceDetail.portHeld.startAgain')}
      </Button>
    </>
  );
}

/** The Dashboard panel's version: the same sentence and buttons as the service's own page. */
export function PortHeldCard({ row, conflict, onRetry }: { row: ServiceRowModel; conflict: PortConflict; onRetry: () => void }) {
  const { t } = useTranslation();
  const toast = useToast();
  const { runAction, isBusy } = useAction();
  const { setRowError, clearRowError, refresh } = useStore();
  const { seen, markSeen } = useSeenFeature('feat-service-other-port');
  const holder = usePortHolder(conflict.port, row.id);
  const key = (way: 'close' | 'move') => `${row.id}-port-${way}`;

  const free = (way: 'close' | 'move') =>
    runAction({
      key: key(way),
      label: way === 'close' ? t('serviceDetail.portHeld.closeStart', { app: holder?.app ?? '' }) : t('serviceDetail.portHeld.use', { port: holder?.other?.port }),
      successToast: false,
      run: async () => {
        const other = holder?.other;
        markSeen();
        try {
          if (way === 'move') {
            if (!other) return;
            await envkit.ports.set(other.patch);
          } else {
            if (!holder?.exe) return;
            await envkit.ports.close?.(conflict.port, holder.exe, holder.pid);
          }
          await envkit.service.start(row.runtime);
          clearRowError(row.id);
          if (way === 'move' && other)
            toast.success(t(other.https ? 'serviceDetail.portHeld.movedWeb' : 'serviceDetail.portHeld.moved', { name: row.name, port: other.https ?? other.port }));
        } catch (err) {
          setRowError(row.id, prettifyError(err));
          rereadPortHolders();
          throw err;
        } finally {
          await refresh();
        }
      },
    });

  // While it moves or closes, what is happening: the failure is about to be out of date.
  const doing = isBusy(key('move'))
    ? t('serviceDetail.portHeld.moving', { name: row.name, port: holder?.other?.port })
    : isBusy(key('close'))
      ? t('serviceDetail.portHeld.closing', { app: holder?.app, name: row.name })
      : null;
  if (doing)
    return (
      <div role="status" className="rounded-lg bg-primary/5 p-3 text-sm text-text-secondary ring-1 ring-inset ring-primary/25">
        {doing}
      </div>
    );

  return (
    <div role="alert" className="flex flex-col gap-3 rounded-lg bg-danger/5 p-3 text-sm text-foreground ring-1 ring-inset ring-danger/25">
      <p>
        <PortHeldText conflict={conflict} holder={holder} />
      </p>
      <div className="flex flex-wrap gap-2">
        <PortHeldActions
          holder={holder}
          busy={isBusy(key('close')) ? 'close' : isBusy(key('move')) ? 'move' : isBusy(`${row.id}-Start`) ? 'retry' : null}
          onClose={() => void free('close')}
          onMove={() => void free('move')}
          onRetry={onRetry}
          isNew={!seen}
        />
      </div>
    </div>
  );
}
