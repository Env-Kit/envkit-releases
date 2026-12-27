/**
 * Servers → SSH → split panes → Broadcast input: pick the panes that receive what is typed
 * (lib/ssh-broadcast.ts). Every connected pane is ticked except those tagged like production; a
 * pane that isn't connected can't be picked. Starting with a production-like pane ticked asks once
 * more, naming them.
 */
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { SshEnvTag, SshTabView } from '@shared/ssh';
import { Icon } from '@/components/Icon';
import { Modal } from '@/components/ui/Modal';
import { Button, Checkbox } from '@/components/ui/primitives';
import { phaseTone, targetLabel } from '@/lib/ssh';
import { allTargets, canStart, defaultTargets, productionTargets, type BroadcastPane } from '@/lib/ssh-broadcast';
import { cn } from '@/lib/utils';
import { EnvChip } from './EnvTags';

export interface BroadcastRow {
  view: SshTabView;
  title: string;
  env: SshEnvTag | null;
}

export function BroadcastDialog({ rows, current, onStart, onClose }: { rows: BroadcastRow[]; current: readonly string[] | null; onStart: (targets: string[]) => void; onClose: () => void }) {
  const { t } = useTranslation();
  const list: BroadcastPane[] = rows.map((r) => ({ tab: r.view.tab, connected: r.view.state.phase === 'connected', warn: !!r.env?.warn }));
  const [picked, setPicked] = useState<string[]>(() => (current ? current.filter((x) => list.some((p) => p.tab === x && p.connected)) : defaultTargets(list)));
  const [confirming, setConfirming] = useState(false);
  const all = allTargets(list);
  const allOn = all.length > 0 && all.every((x) => picked.includes(x));
  const prod = productionTargets(list, picked);
  const ok = canStart(list, picked);
  // Two panes on one session share a title: the pane's number tells them apart.
  const numberOf = (tab: string) => rows.findIndex((r) => r.view.tab === tab) + 1;
  const titleOf = (tab: string) => {
    const title = rows.find((r) => r.view.tab === tab)?.title ?? tab;
    return rows.filter((r) => r.title === title).length > 1 ? `${title} (${t('ssh.broadcast.paneN', { n: numberOf(tab) })})` : title;
  };
  const toggle = (tab: string, on: boolean) => setPicked((cur) => (on ? [...cur.filter((x) => x !== tab), tab] : cur.filter((x) => x !== tab)));
  const start = () => {
    if (!ok) return;
    if (prod.length > 0 && !confirming) {
      setConfirming(true);
      return;
    }
    // In pane order.
    onStart(list.filter((p) => picked.includes(p.tab)).map((p) => p.tab));
  };

  return (
    <Modal open onClose={onClose} title={confirming ? t('ssh.broadcast.prodTitle') : t('ssh.broadcast.title')} className="max-w-md" guardChanges={false}>
      {confirming ? (
        <div className="flex flex-col gap-3">
          <p className="flex items-start gap-2 text-sm">
            <Icon name="levelWarning" size={16} className="mt-0.5 shrink-0 text-warning" aria-hidden />
            <span>{t('ssh.broadcast.prodBody', { names: prod.map(titleOf).join(', '), count: prod.length })}</span>
          </p>
          <div className="flex flex-wrap justify-end gap-2">
            <Button onClick={() => setConfirming(false)}>{t('ssh.broadcast.back')}</Button>
            <Button variant="danger" autoFocus onClick={start}>
              {t('ssh.broadcast.prodConfirm', { count: prod.length })}
            </Button>
          </div>
        </div>
      ) : (
        <form
          className="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            start();
          }}
        >
          <p className="text-sm text-text-secondary">{t('ssh.broadcast.body')}</p>
          <label className="flex items-center gap-2 text-sm font-medium">
            <Checkbox checked={allOn} disabled={all.length === 0} onChange={(e) => setPicked(e.target.checked ? all : [])} />
            {t('ssh.broadcast.all')}
          </label>
          <ul className="ssh-bcast-list" aria-label={t('ssh.broadcast.panes')}>
            {rows.map((r, i) => {
              const p = list.find((x) => x.tab === r.view.tab)!;
              return (
                <li key={r.view.tab}>
                  <label className={cn('ssh-bcast-row', !p.connected && 'is-off')}>
                    <Checkbox checked={p.connected && picked.includes(p.tab)} disabled={!p.connected} onChange={(e) => toggle(p.tab, e.target.checked)} />
                    <span className={cn('ssh-cd', phaseTone(r.view.state.phase))} aria-hidden />
                    <span className="flex min-w-0 flex-col">
                      <span className="ssh-trunc ssh-ltr">{r.title}</span>
                      <span className="ssh-trunc text-xs text-text-muted">
                        {t('ssh.broadcast.paneN', { n: i + 1 })} · <span dir="ltr">{targetLabel(r.view)}</span>
                      </span>
                    </span>
                    {r.env && <EnvChip env={r.env} />}
                    {!p.connected && <span className="text-xs text-text-muted">{t('ssh.broadcast.offline')}</span>}
                  </label>
                </li>
              );
            })}
          </ul>
          <p className="text-xs text-text-muted">{ok ? t('ssh.broadcast.note') : t('ssh.broadcast.needTwo')}</p>
          <div className="flex flex-wrap justify-end gap-2">
            <Button type="button" onClick={onClose}>
              {t('ssh.cancel')}
            </Button>
            <Button type="submit" variant="primary" disabled={!ok} autoFocus>
              {current ? t('ssh.broadcast.update') : t('ssh.broadcast.start')}
            </Button>
          </div>
        </form>
      )}
    </Modal>
  );
}
