/**
 * Servers → session → Environment: the tag chip, the editor's picker and the "Manage…" dialog for
 * custom tags (name, color, treat like production). The rules live in lib/ssh-env.ts; custom tags
 * are stored in sessions.json by envkit-core (ssh.saveEnv / ssh.deleteEnv).
 */
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { SshEnvTag } from '@shared/ssh';
import { ConfirmModal } from '@/components/ConfirmModal';
import { Icon } from '@/components/Icon';
import { Modal } from '@/components/ui/Modal';
import { Button, Field, Input, Toggle } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { chipStyle, ENV_COLORS, envCss } from '@/lib/ssh-env';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));

/** A tinted chip: the tag name in its color, a low-alpha border, no fill. A production-like tag says so in its title. */
export function EnvChip({ env, className }: { env: SshEnvTag; className?: string }) {
  const { t } = useTranslation();
  return (
    <span className={cn('ssh-env', env.warn && 'warn', className)} style={chipStyle(env)} title={env.warn ? t('ssh.env.warnTitle', { name: env.name }) : env.name}>
      {env.warn && <Icon name="levelWarning" size={11} aria-hidden />}
      {env.name}
    </span>
  );
}

/** The custom tags: list, add, edit, delete (the built-ins are shown, not editable). */
export function EnvManager({ envs, onClose, onChanged }: { envs: SshEnvTag[]; onClose: () => void; onChanged: () => void }) {
  const { t } = useTranslation();
  const toast = useToast();
  const api = envkit.ssh;
  const [form, setForm] = useState<{ id?: string; name: string; color: string; warn: boolean } | null>(null);
  const [deleting, setDeleting] = useState<SshEnvTag | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const custom = envs.filter((e) => !e.builtin);

  const save = async () => {
    if (!form || !api?.saveEnv) return;
    setBusy(true);
    setError(null);
    try {
      await api.saveEnv(form);
      toast.success(t('ssh.env.saved'));
      setForm(null);
      onChanged();
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <Modal open={deleting === null} onClose={onClose} title={t('ssh.env.manageTitle')} className="max-w-lg" guardChanges={false}>
        <div className="flex flex-col gap-4">
          <p className="m-0 text-sm text-text-secondary">{t('ssh.env.hint')}</p>
          <div className="flex flex-wrap gap-2" aria-label={t('ssh.env.builtin')} role="group">
            {envs
              .filter((e) => e.builtin)
              .map((e) => (
                <EnvChip key={e.id} env={e} />
              ))}
          </div>
          {custom.length > 0 && (
            <ul className="ssh-snip-manage" aria-label={t('ssh.env.custom')}>
              {custom.map((e) => (
                <li key={e.id}>
                  <div className="min-w-0 grow">
                    <EnvChip env={e} />
                  </div>
                  <Button size="sm" variant="ghost" aria-label={t('ssh.env.edit', { name: e.name })} onClick={() => setForm({ id: e.id, name: e.name, color: e.color, warn: e.warn })}>
                    <Icon name="edit" size={14} />
                  </Button>
                  <Button size="sm" variant="ghost" aria-label={t('ssh.env.delete', { name: e.name })} onClick={() => setDeleting(e)}>
                    <Icon name="trash" size={14} />
                  </Button>
                </li>
              ))}
            </ul>
          )}
          {form ? (
            <form
              className="flex flex-col gap-3 rounded-lg border border-border p-3"
              onSubmit={(e) => {
                e.preventDefault();
                void save();
              }}
            >
              <Field label={t('ssh.env.name')}>
                <Input autoFocus value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} placeholder={t('ssh.env.namePlaceholder')} maxLength={40} required />
              </Field>
              <Field label={t('ssh.env.color')} group>
                <div className="flex gap-2">
                  {Object.keys(ENV_COLORS).map((c) => (
                    <button
                      key={c}
                      type="button"
                      aria-label={c}
                      aria-pressed={form.color === c}
                      className="size-6 rounded-full ring-offset-2 ring-offset-surface aria-pressed:ring-2 aria-pressed:ring-ring"
                      style={{ background: envCss(c) }}
                      onClick={() => setForm({ ...form, color: c })}
                    />
                  ))}
                </div>
              </Field>
              <Toggle label={t('ssh.env.warn')} checked={form.warn} onChange={(v) => setForm({ ...form, warn: v })} />
              <p className="m-0 text-xs text-text-muted">{t('ssh.env.warnHint')}</p>
              {error && (
                <p role="alert" className="m-0 text-sm text-danger">
                  {error}
                </p>
              )}
              <div className="flex flex-wrap justify-end gap-2">
                <Button type="button" size="sm" onClick={() => setForm(null)}>
                  {t('ssh.cancel')}
                </Button>
                <Button type="submit" size="sm" variant="primary" busy={busy} disabled={!form.name.trim()}>
                  {t('ssh.save')}
                </Button>
              </div>
            </form>
          ) : (
            <div>
              <Button size="sm" onClick={() => setForm({ name: '', color: 'violet', warn: false })} disabled={!api?.saveEnv}>
                <Icon name="plus" size={14} />
                {t('ssh.env.add')}
              </Button>
            </div>
          )}
        </div>
      </Modal>
      <ConfirmModal
        open={deleting !== null}
        onClose={() => setDeleting(null)}
        title={t('ssh.env.deleteTitle')}
        message={t('ssh.env.deleteBody', { name: deleting?.name ?? '' })}
        confirmLabel={t('ssh.delete')}
        onConfirm={async () => {
          if (!deleting || !api?.deleteEnv) return;
          try {
            await api.deleteEnv(deleting.id);
            toast.success(t('ssh.env.deleted'));
            onChanged();
          } catch (e) {
            toast.error(errText(e), { reported: false });
          }
          setDeleting(null);
        }}
      />
    </>
  );
}
