import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { ConfirmModal } from '@/components/ConfirmModal';
import { OverflowMenu, type OverflowMenuItem } from '@/components/ui/OverflowMenu';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { canDeleteLog } from '@/lib/log-view';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';

export interface LogFileMenuSource {
  id: string;
  label: string;
  kind: string;
  path?: string;
  size?: number | null;
  logical?: boolean;
}

/**
 * The ⋯ menu of one log file (Logs viewer v2): Save a copy, Reveal in folder,
 * Clear, Delete. Clear and Delete ask first. Delete is offered only where it
 * is safe (see `canDeleteLog`): a file a service keeps open is cleared, not
 * deleted.
 */
export function LogFileMenu({
  src,
  onChanged,
  className,
}: {
  src: LogFileMenuSource;
  /** After Clear / Delete. */
  onChanged: (what: 'cleared' | 'deleted') => void;
  className?: string;
  /** Show the one "new" dot (only on the first menu in a list). */
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const { runAction } = useAction();
  const [confirm, setConfirm] = useState<'clear' | 'delete' | null>(null);
  const exists = src.size != null;
  const deletable = canDeleteLog(src);

  const items: OverflowMenuItem[] = [
    {
      id: 'save',
      label: t('logs.v2.saveAs'),
      icon: 'download',
      disabled: !exists,
      onSelect: () =>
        runAction({
          key: `log-save-${src.id}`,
          successToast: false,
          run: async () => {
            const to = await envkit.logs.saveAs(src.id);
            if (to) toast.success(t('logs.v2.savedTo', { path: to }));
          },
        }),
    },
    {
      id: 'reveal',
      label: t('logs.v2.reveal'),
      icon: 'folder',
      disabled: !exists,
      onSelect: () => runAction({ key: `log-reveal-${src.id}`, successToast: false, run: () => envkit.logs.reveal(src.id) }),
    },
    { id: 'clear', label: t('logs.clear'), icon: 'clear', disabled: !exists, onSelect: () => setConfirm('clear') },
    {
      id: 'delete',
      label: deletable ? t('logs.delete') : t('logs.v2.deleteInUse'),
      icon: 'trash',
      danger: true,
      disabled: !exists || !deletable,
      onSelect: () => setConfirm('delete'),
    },
  ];

  return (
    <span className={cn('relative inline-flex', className)}>
      <OverflowMenu items={items} label={t('logs.v2.fileMenu', { name: src.label })} size="sm" />
      <ConfirmModal
        open={confirm !== null}
        onClose={() => setConfirm(null)}
        onConfirm={() => {
          const what = confirm;
          setConfirm(null);
          runAction({
            key: `log-${what}-${src.id}`,
            successToast: false,
            run: async () => {
              if (what === 'delete') {
                await envkit.logs.delete(src.id);
                toast.success(t('logs.deleted'));
                onChanged('deleted');
              } else {
                await envkit.logs.clear(src.id);
                toast.success(t('logs.cleared'));
                onChanged('cleared');
              }
            },
          });
        }}
        title={confirm === 'delete' ? t('confirm2.logDeleteTitle') : t('confirm.logClearTitle')}
        message={confirm === 'delete' ? t('logs.deleteConfirm', { name: src.label }) : t('confirm.logClearBody', { name: src.label })}
        confirmLabel={confirm === 'delete' ? t('logs.delete') : t('logs.clear')}
      />
    </span>
  );
}
