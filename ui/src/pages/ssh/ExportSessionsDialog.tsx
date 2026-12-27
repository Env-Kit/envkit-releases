/**
 * Servers → ⋯ → Export: the sessions (with tags, jump hosts and snippets) as plain JSON, or,
 * with "Include saved passwords", as an encrypted .ekx file (argon2id + XChaCha20-Poly1305 in
 * envkitd) that can also carry the private key files. The passphrase can't be recovered.
 * The import side (passphrase prompt, conflict choice) is ImportSessionsDialog below.
 */
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { SshExportOptions, SshImportConflict } from '@shared/ssh';
import { Modal } from '@/components/ui/Modal';
import { Button, Checkbox, Field, FieldError, Hint, Input, Radio, Toggle } from '@/components/ui/primitives';

/** The shortest passphrase (envkitd refuses shorter ones too). No composition rules. */
export const MIN_EXPORT_PASSPHRASE = 10;

export interface ExportForm {
  includeSecrets: boolean;
  passphrase: string;
  confirm: string;
  includeKeys: boolean;
}

/** Why the form can't be sent yet (an i18n key under ssh.exportDialog), or null. */
export function exportFormError(f: ExportForm): 'minLength' | 'mismatch' | null {
  if (!f.includeSecrets) return null;
  // Characters, not UTF-16 units: "é" or an emoji counts once, as in envkitd.
  if ([...f.passphrase].length < MIN_EXPORT_PASSPHRASE) return 'minLength';
  if (f.passphrase !== f.confirm) return 'mismatch';
  return null;
}

/** The export op's options for a valid form. */
export function exportOptions(f: ExportForm): SshExportOptions {
  return f.includeSecrets ? { passphrase: f.passphrase, includeSecrets: true, includeKeys: f.includeKeys } : {};
}

export function ExportSessionsDialog({ onClose, onExport }: { onClose: () => void; onExport: (opts: SshExportOptions) => Promise<boolean> }) {
  const { t } = useTranslation();
  const [form, setForm] = useState<ExportForm>({ includeSecrets: false, passphrase: '', confirm: '', includeKeys: false });
  const [touched, setTouched] = useState(false);
  const [busy, setBusy] = useState(false);
  const error = exportFormError(form);
  const set = (p: Partial<ExportForm>) => setForm((f) => ({ ...f, ...p }));
  // The length shows once typed; the mismatch only once the second field has something.
  const shown = error === 'minLength' ? (touched && form.passphrase ? error : null) : error === 'mismatch' ? (form.confirm ? error : null) : null;

  return (
    <Modal open onClose={onClose} title={t('ssh.exportDialog.title')} guardChanges={form.includeSecrets && form.passphrase.length > 0}>
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          setTouched(true);
          if (error || busy) return;
          setBusy(true);
          void onExport(exportOptions(form)).then((done) => {
            setBusy(false);
            if (done) onClose();
          });
        }}
      >
        <p className="m-0 text-sm text-text-secondary">{t('ssh.exportDialog.body')}</p>
        <Toggle label={t('ssh.exportDialog.includeSecrets')} checked={form.includeSecrets} onChange={(on) => set({ includeSecrets: on })} />
        {form.includeSecrets && (
          <>
            <Field label={t('ssh.exportDialog.passphrase')}>
              <Input type="password" autoFocus autoComplete="new-password" value={form.passphrase} onChange={(e) => set({ passphrase: e.target.value })} onBlur={() => setTouched(true)} aria-describedby={shown === 'minLength' ? 'ekx-err' : undefined} />
            </Field>
            <Field label={t('ssh.exportDialog.confirm')}>
              <Input type="password" autoComplete="new-password" value={form.confirm} onChange={(e) => set({ confirm: e.target.value })} aria-describedby={shown === 'mismatch' ? 'ekx-err' : undefined} />
            </Field>
            {shown && <FieldError id="ekx-err">{t(`ssh.exportDialog.${shown}`, { n: MIN_EXPORT_PASSPHRASE })}</FieldError>}
            <Hint className="m-0">{t('ssh.exportDialog.noRecovery')}</Hint>
            <label className="flex items-start gap-2 text-sm">
              <Checkbox className="mt-0.5" checked={form.includeKeys} onChange={(e) => set({ includeKeys: e.target.checked })} />
              <span>
                {t('ssh.exportDialog.includeKeys')}
                <span className="block text-xs text-text-secondary">{t('ssh.exportDialog.keysHint')}</span>
              </span>
            </label>
          </>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          <Button type="button" onClick={onClose}>
            {t('ssh.cancel')}
          </Button>
          <Button type="submit" variant="primary" disabled={busy || (form.includeSecrets && error !== null)}>
            {t('ssh.exportDialog.save')}
          </Button>
        </div>
      </form>
    </Modal>
  );
}

/** What the import asks: the passphrase of an encrypted file, or what to do with sessions already here. */
export type ImportAsk = { path: string; step: 'passphrase'; error?: string } | { path: string; step: 'conflict'; passphrase?: string; conflicts: number };

export function ImportSessionsDialog({ ask, onClose, onSubmit }: { ask: ImportAsk; onClose: () => void; onSubmit: (opts: { passphrase?: string; onConflict?: SshImportConflict }) => Promise<void> }) {
  const { t } = useTranslation();
  const [passphrase, setPassphrase] = useState('');
  const [choice, setChoice] = useState<SshImportConflict>('skip');
  const [busy, setBusy] = useState(false);
  const run = (opts: { passphrase?: string; onConflict?: SshImportConflict }) => {
    setBusy(true);
    void onSubmit(opts).finally(() => setBusy(false));
  };
  const name = ask.path.split(/[\\/]/).pop() ?? ask.path;

  return (
    <Modal open onClose={onClose} title={t('ssh.importDialog.title')} guardChanges={false}>
      {ask.step === 'passphrase' ? (
        <form
          className="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            if (passphrase && !busy) run({ passphrase });
          }}
        >
          <p className="m-0 text-sm text-text-secondary">{t('ssh.importDialog.passphraseBody', { file: name })}</p>
          <Field label={t('ssh.exportDialog.passphrase')}>
            <Input type="password" autoFocus autoComplete="off" value={passphrase} onChange={(e) => setPassphrase(e.target.value)} aria-describedby={ask.error ? 'ekx-import-err' : undefined} />
          </Field>
          {ask.error && <FieldError id="ekx-import-err">{ask.error}</FieldError>}
          <div className="flex flex-wrap justify-end gap-2">
            <Button type="button" onClick={onClose}>
              {t('ssh.cancel')}
            </Button>
            <Button type="submit" variant="primary" disabled={!passphrase || busy}>
              {t('ssh.importDialog.open')}
            </Button>
          </div>
        </form>
      ) : (
        <form
          className="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            if (!busy) run({ passphrase: ask.passphrase, onConflict: choice });
          }}
        >
          <p className="m-0 text-sm text-text-secondary">{t('ssh.importDialog.conflictBody', { n: ask.conflicts })}</p>
          <div role="radiogroup" aria-label={t('ssh.importDialog.conflictLabel')} className="flex flex-col gap-2">
            {(['skip', 'replace', 'copy'] as const).map((c) => (
              <label key={c} className="flex items-center gap-2 text-sm">
                <Radio name="ekx-conflict" checked={choice === c} onChange={() => setChoice(c)} />
                {t(`ssh.importDialog.${c}`)}
              </label>
            ))}
          </div>
          <div className="flex flex-wrap justify-end gap-2">
            <Button type="button" onClick={onClose}>
              {t('ssh.cancel')}
            </Button>
            <Button type="submit" variant="primary" disabled={busy}>
              {t('ssh.importDialog.open')}
            </Button>
          </div>
        </form>
      )}
    </Modal>
  );
}
