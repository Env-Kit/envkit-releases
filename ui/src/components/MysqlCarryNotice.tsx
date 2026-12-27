import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Callout } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { useConfirm } from '@/lib/use-confirm';

/**
 * A MySQL/MariaDB data move that a launch couldn't finish (status.mysqlCarry), on the Dashboard
 * and the MySQL page: what happened (envkitd's message), and the one way out its state allows.
 * A committed move is FINISHED (the new version keeps the moved databases); one before its
 * commit is DISCARDED (the copy set aside, the target's own data put back; the source version's
 * data was never changed). The button shows only while envkitd allows it (`canAct`); otherwise
 * the reason is shown, with "Stop it" for a private upgrade server left running.
 */
export function MysqlCarryNotice() {
  const { t } = useTranslation();
  const toast = useToast();
  const { status, refresh } = useStore();
  const { confirm, dialog } = useConfirm();
  const [busy, setBusy] = useState(false);
  const carry = status?.mysqlCarry;
  if (!carry) return null;
  const finish = carry.action === 'finish';

  const act = async () => {
    if (!envkit.services.discardMysqlCarry) return;
    const ok = await confirm({
      title: t(finish ? 'serviceDetail.dbCarryFinishTitle' : 'serviceDetail.dbCarryDiscardTitle'),
      message: t(finish ? 'serviceDetail.dbCarryFinishConfirm' : 'serviceDetail.dbCarryDiscardConfirm', { version: carry.to ?? '' }),
      confirmLabel: t(finish ? 'serviceDetail.dbCarryFinishButton' : 'serviceDetail.dbCarryDiscardButton'),
      variant: finish ? 'primary' : 'danger',
    });
    if (!ok) return;
    setBusy(true);
    try {
      const r = await envkit.services.discardMysqlCarry();
      toast.success(t(r.finished ? 'serviceDetail.dbCarryFinished' : 'serviceDetail.dbCarryDiscarded'));
      // A folder EnvKit can't tell apart from the newest data is never called "incomplete".
      if (r.kept) toast.info(t(r.keptUnsure ? 'serviceDetail.dbCarryKeptUnsure' : 'serviceDetail.dbCarryKept', { path: r.kept }));
      if (r.note) toast.info(r.note);
      for (const w of r.warnings ?? []) toast.info(w);
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
      await refresh();
    }
  };

  const stopServer = async () => {
    if (!envkit.services.stopMysqlCarryServer) return;
    setBusy(true);
    try {
      await envkit.services.stopMysqlCarryServer();
      toast.success(t('serviceDetail.dbCarryStopped'));
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
      await refresh();
    }
  };

  return (
    <>
      <Callout
        tone="warning"
        title={t('serviceDetail.dbCarryPanelTitle')}
        actions={
          carry.canAct ? (
            <Button size="sm" variant="outline" disabled={busy} onClick={() => void act()}>
              {t(finish ? 'serviceDetail.dbCarryFinishButton' : 'serviceDetail.dbCarryDiscardButton')}
            </Button>
          ) : carry.serverRunning ? (
            <Button size="sm" variant="outline" disabled={busy} onClick={() => void stopServer()}>
              {t('serviceDetail.dbCarryStopServerButton')}
            </Button>
          ) : undefined
        }
      >
        <pre className="whitespace-pre-wrap font-sans">{carry.canAct || !carry.reason ? carry.message : `${carry.message}\n\n${carry.reason}`}</pre>
      </Callout>
      {dialog}
    </>
  );
}
