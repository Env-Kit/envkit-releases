/**
 * Servers → a session's ⋯ → Move to group…: the keyboard (and pointer-free) way to do what dragging
 * a row onto a group does. Pick a group, No group, or name a new one; the session goes to the end.
 */
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { SshSession } from '@shared/ssh';
import { Modal } from '@/components/ui/Modal';
import { Button, Input, Radio } from '@/components/ui/primitives';

const NEW = '\0new';

export function MoveToGroupDialog({ session, groups, onClose, onMove }: { session: SshSession; groups: string[]; onClose: () => void; onMove: (group: string | null) => Promise<boolean> }) {
  const { t } = useTranslation();
  const current = session.group?.trim() || null;
  // Starts on the first other choice, so Enter moves it somewhere.
  const choices: (string | null)[] = [...groups, null];
  const [pick, setPick] = useState<string>(() => {
    const first = choices.find((g) => g !== current);
    return first === undefined ? NEW : (first ?? '');
  });
  const [name, setName] = useState('');
  const [busy, setBusy] = useState(false);
  const target = pick === NEW ? name.trim() || undefined : pick === '' ? null : pick;
  const valid = target !== undefined && target !== current && (typeof target !== 'string' || target.length <= 60);

  return (
    <Modal open onClose={onClose} title={t('ssh.move.title', { name: session.name })} guardChanges={false}>
      <form
        className="flex flex-col gap-3"
        onSubmit={async (e) => {
          e.preventDefault();
          if (!valid || busy) return;
          setBusy(true);
          const ok = await onMove(target ?? null);
          setBusy(false);
          if (ok) onClose();
        }}
      >
        <fieldset className="m-0 flex flex-col gap-1 border-0 p-0">
          <legend className="sr-only">{t('ssh.move.toGroup')}</legend>
          {choices.map((g) => (
            <label key={g ?? '\0'} className="ssh-movechoice">
              <Radio name="ssh-move-group" checked={pick === (g ?? '')} disabled={g === current} onChange={() => setPick(g ?? '')} />
              <span className={g === current ? 'text-text-muted' : undefined}>{g ?? t('ssh.ungrouped')}</span>
            </label>
          ))}
          <label className="ssh-movechoice">
            <Radio name="ssh-move-group" checked={pick === NEW} onChange={() => setPick(NEW)} />
            {t('ssh.move.newGroup')}
          </label>
          {pick === NEW && (
            <div className="ps-8">
              <Input autoFocus value={name} maxLength={60} onChange={(e) => setName(e.target.value)} placeholder={t('ssh.move.newGroupPlaceholder')} aria-label={t('ssh.move.newGroupPlaceholder')} />
            </div>
          )}
        </fieldset>
        <div className="flex flex-wrap justify-end gap-2">
          <Button type="button" onClick={onClose}>
            {t('ssh.cancel')}
          </Button>
          <Button type="submit" variant="primary" disabled={!valid} busy={busy}>
            {t('ssh.move.submit')}
          </Button>
        </div>
      </form>
    </Modal>
  );
}
