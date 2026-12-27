/**
 * Files → a copy or move whose files already exist at the destination: asked before anything
 * starts (xfer.copy with policy `ask` answers the list). One file at a time, with both sides'
 * size and date; Overwrite / Skip / Keep both (rename) / Only if newer, and Apply to all.
 */
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { fileDate } from '@/components/files/FileList';
import { Modal } from '@/components/ui/Modal';
import { Button, Checkbox } from '@/components/ui/primitives';
import { newerSide, type ConflictChoice, type ConflictState } from '@/lib/files';
import { formatSize } from '@/lib/ssh';

export function ConflictDialog({ state, lang, onAnswer, onCancel }: { state: ConflictState; lang: string; onAnswer: (choice: ConflictChoice, all: boolean) => void; onCancel: () => void }) {
  const { t } = useTranslation();
  const [all, setAll] = useState(false);
  const c = state.list[state.index];
  if (!c) return null;
  const left = state.list.length - state.index;
  const newer = newerSide(c);
  const side = (label: string, size: number | null, mtime: number | null, isNewer: boolean) => (
    <div className="fv-cside">
      <span className="text-xs text-text-muted">{label}</span>
      <span className="text-sm tabular-nums" dir="ltr">
        {typeof size === 'number' ? formatSize(size) : '—'}
      </span>
      <span className="text-xs text-text-secondary">
        {fileDate(mtime, lang) || '—'}
        {isNewer && <span className="fv-newer">{t('files.conflict.newer')}</span>}
      </span>
    </div>
  );
  const answer = (choice: ConflictChoice) => onAnswer(choice, all);
  return (
    <Modal open onClose={onCancel} title={t('files.conflict.title')} guardChanges={false} className="max-w-xl">
      <div className="flex flex-col gap-4">
        <p className="m-0 text-sm text-text-secondary">{t('files.conflict.body', { count: state.list.length })}</p>
        <div className="fv-cname" dir="ltr" title={c.dst}>
          {c.name}
        </div>
        <div className="grid grid-cols-2 gap-3">
          {side(t('files.conflict.incoming'), c.srcSize, c.srcMtime, newer === 'src')}
          {side(t('files.conflict.existing'), c.dstSize, c.dstMtime, newer === 'dst')}
        </div>
        {left > 1 && (
          <label className="inline-flex items-center gap-2 text-sm">
            <Checkbox checked={all} onChange={(e) => setAll(e.target.checked)} />
            {t('files.conflict.applyAll', { count: left })}
          </label>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          <Button variant="ghost" className="me-auto" onClick={onCancel}>
            {t('common.cancel')}
          </Button>
          <Button variant="outline" onClick={() => answer('skip')}>
            {t('files.conflict.skip')}
          </Button>
          <Button variant="outline" onClick={() => answer('rename')}>
            {t('files.conflict.rename')}
          </Button>
          <Button variant="outline" onClick={() => answer('ifNewer')}>
            {t('files.conflict.ifNewer')}
          </Button>
          <Button variant="primary" onClick={() => answer('overwrite')}>
            {t('files.conflict.overwrite')}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
