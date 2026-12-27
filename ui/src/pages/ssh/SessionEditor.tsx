/**
 * Servers → SSH: add or edit a session (a side drawer). The user defaults to root. A password or
 * key passphrase typed here goes to the OS credential store through envkitd and is never shown
 * again; "Forget" removes it.
 */
import { useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { SshAuthKind, SshEnvTag, SshSession, SshSessionInput } from '@shared/ssh';
import { Modal } from '@/components/ui/Modal';
import { Combobox } from '@/components/ui/Combobox';
import { Dropdown } from '@/components/ui/Dropdown';
import { ChoiceList, FormFooter, FormSection } from '@/components/ui/form';
import { PasswordInput } from '@/components/ui/PasswordInput';
import { Button, Field, Input, NewDot, Toggle } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { jumpCandidates, targetLabel } from '@/lib/ssh';
import { useSeenFeature } from '@/lib/seen-feature';
import { useToast } from '@/lib/toast';
import { EnvkitKeyLine } from './EnvkitKeyLine';
import { EnvManager } from './EnvTags';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));

const COLORS = ['', '#a78bfa', '#60a5fa', '#f59e0b', '#f472b6', '#94a3b8'];

export function SessionEditor({
  open,
  session,
  groups,
  sessions = [],
  envs = [],
  onEnvsChanged,
  onClose,
  onSaved,
}: {
  open: boolean;
  session: SshSession | null;
  groups: string[];
  /** The saved sessions (the jump host picker); none on an older envkitd. */
  sessions?: SshSession[];
  /** Every environment tag (built-ins + custom, lib/ssh-env.ts); none on an older envkitd. */
  envs?: SshEnvTag[];
  onEnvsChanged?: () => void;
  onClose: () => void;
  onSaved: (s: SshSession) => void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [opened] = useState<SshSessionInput>(() => ({
    id: session?.id,
    name: session?.name ?? '',
    host: session?.host ?? '',
    port: session?.port ?? 22,
    user: session?.user ?? 'root',
    auth: session?.auth ?? 'envkit',
    keyPath: session?.keyPath ?? '',
    group: session?.group ?? '',
    color: session?.color ?? '',
    favorite: session?.favorite ?? false,
    startupDir: session?.startupDir ?? '',
    followCwd: session?.followCwd ?? true,
    shellIntegration: session?.shellIntegration ?? true,
    // Sent on every save, so a save never turns an "off" back on.
    serverStats: session?.serverStats ?? true,
    aiAllowed: session?.aiAllowed ?? false,
    // Kept as it is when it isn't offered (an older envkitd), so a save never drops it.
    env: session?.env ?? '',
    // A jump host that is gone isn't kept (saving it would be refused): the picker shows Direct.
    jumpId: session?.jumpMissing ? '' : (session?.jumpId ?? ''),
  }));
  const [f, setF] = useState(opened);
  // "Connect through (jump host)" is new.
  const jumpFeature = useSeenFeature('feat-ssh-jump-host');
  const candidates = jumpCandidates(sessions, session?.id ?? '');
  // Environment tags are new (Servers → session → Environment).
  const envFeature = useSeenFeature('feat-ssh-env-tags');
  const [managing, setManaging] = useState(false);
  const envsOn = envs.length > 0;
  // "Let AI tools use this server" is new (MCP's ssh_* tools).
  const aiFeature = useSeenFeature('feat-ssh-ai-access');
  // "Show server status" (the status row under the terminal), with an envkitd that has ssh.stats.
  const statsOn = !!envkit.ssh?.caps?.().stats;
  const [password, setPassword] = useState('');
  const [passphrase, setPassphrase] = useState('');
  const [forget, setForget] = useState(false);
  const [hostMissing, setHostMissing] = useState(false);
  const hostRef = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const set = <K extends keyof SshSessionInput>(k: K, v: SshSessionInput[K]) => setF((x) => ({ ...x, [k]: v }));
  const api = envkit.ssh;
  // Kept over a visit to the environment tags (this dialog closes meanwhile and comes back).
  const changed = password !== '' || passphrase !== '' || forget || (Object.keys(f) as (keyof SshSessionInput)[]).some((k) => f[k] !== opened[k]);

  const save = async () => {
    if (!api) return;
    if (!f.host) {
      setHostMissing(true);
      hostRef.current?.focus();
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const secrets: { password?: string | null; passphrase?: string | null } = {};
      if (f.auth === 'password') {
        if (password) secrets.password = password;
        else if (forget) secrets.password = null;
      }
      if (f.auth === 'keyFile') {
        if (passphrase) secrets.passphrase = passphrase;
        else if (forget) secrets.passphrase = null;
      }
      const saved = await api.saveSession({ ...f, port: Number(f.port) || 22 }, secrets);
      onSaved(saved);
      onClose();
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };

  const pickKey = async () => {
    try {
      const p = await api?.pickKeyFile();
      if (p) set('keyPath', p);
    } catch (e) {
      toast.error(errText(e), { reported: false });
    }
  };

  const authOptions: { value: SshAuthKind; label: string; hint: string }[] = [
    { value: 'envkit', label: t('ssh.auth.envkit'), hint: t('ssh.authHint.envkit') },
    { value: 'keyFile', label: t('ssh.auth.keyFile'), hint: t('ssh.authHint.keyFile') },
    { value: 'password', label: t('ssh.auth.password'), hint: t('ssh.authHint.password') },
    { value: 'agent', label: t('ssh.auth.agent'), hint: t('ssh.authHint.agent') },
  ];
  const saved = f.auth === 'password' ? session?.hasPassword : f.auth === 'keyFile' ? session?.hasPassphrase : false;

  return (
    <>
      <Modal open={open && !managing} onClose={onClose} title={session ? t('ssh.editTitle', { name: session.name }) : t('ssh.newTitle')} changed={changed} side>
        <form
          noValidate
          className="flex min-h-full flex-col gap-6"
          onSubmit={(e) => {
            e.preventDefault();
            if (!busy) void save();
          }}
        >
          <FormSection title={t('ssh.section.server')}>
            <div className="grid grid-cols-[minmax(0,1fr)_6.5rem] items-start gap-3">
              <Field label={t('ssh.field.host')} error={hostMissing ? t('files.store.err.host') : null}>
                <Input
                  ref={hostRef}
                  dir="ltr"
                  value={f.host}
                  onChange={(e) => {
                    set('host', e.target.value.trim());
                    setHostMissing(false);
                  }}
                  placeholder="203.0.113.10"
                  aria-required
                  autoFocus={!session}
                  spellCheck={false}
                />
              </Field>
              <Field label={t('ssh.field.port')}>
                <Input dir="ltr" inputMode="numeric" value={String(f.port ?? 22)} onChange={(e) => set('port', Number(e.target.value.replace(/\D/g, '')) || ('' as unknown as number))} />
              </Field>
            </div>
            <Field label={t('ssh.field.user')}>
              <Input dir="ltr" value={f.user ?? ''} onChange={(e) => set('user', e.target.value.trim())} placeholder="root" spellCheck={false} />
            </Field>
            {sessions.length > 0 && (
              <Field label={t('ssh.jump.field')} group>
                <div className="flex items-center gap-2">
                  <div className="grow">
                    <Dropdown<string>
                      value={candidates.some((c) => c.id === f.jumpId) ? (f.jumpId ?? '') : ''}
                      options={[{ value: '', label: t('ssh.jump.none') }, ...candidates.map((c) => ({ value: c.id, label: c.name, hint: targetLabel(c) }))]}
                      onChange={(v) => {
                        set('jumpId', v);
                        jumpFeature.markSeen();
                      }}
                      ariaLabel={t('ssh.jump.field')}
                    />
                  </div>
                  {!jumpFeature.seen && <NewDot title={t('nav.newFeature')} />}
                </div>
                <span className="text-xs text-text-muted">{t('ssh.jump.hint')}</span>
                {session?.jumpMissing && !f.jumpId && <span className="text-xs text-warning">{t('ssh.jump.missing')}</span>}
              </Field>
            )}
          </FormSection>
          <FormSection title={t('ssh.section.signIn')}>
            <ChoiceList<SshAuthKind> label={t('ssh.field.auth')} value={f.auth ?? 'envkit'} options={authOptions} onChange={(v) => set('auth', v)} />
            {f.auth === 'envkit' && <EnvkitKeyLine />}
            {f.auth === 'keyFile' && (
              <>
                <Field label={t('ssh.field.keyPath')} group>
                  <div className="flex gap-2">
                    <Input dir="ltr" aria-label={t('ssh.field.keyPath')} value={f.keyPath ?? ''} onChange={(e) => set('keyPath', e.target.value)} placeholder="~/.ssh/id_ed25519" spellCheck={false} />
                    <Button type="button" variant="outline" onClick={() => void pickKey()}>
                      {t('ssh.browse')}
                    </Button>
                  </div>
                </Field>
                <Field label={saved ? t('ssh.field.passphraseSaved') : t('ssh.field.passphrase')}>
                  <PasswordInput value={passphrase} onChange={(e) => setPassphrase(e.target.value)} autoComplete="off" placeholder={saved ? '••••••••' : t('ssh.optional')} />
                </Field>
              </>
            )}
            {f.auth === 'password' && (
              <Field label={saved ? t('ssh.field.passwordSaved') : t('ssh.field.password')}>
                <PasswordInput value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="off" placeholder={saved ? '••••••••' : t('ssh.passwordAskEachTime')} />
              </Field>
            )}
            {saved && (
              <Toggle label={t('ssh.forgetSecret')} checked={forget} onChange={setForget} />
            )}
          </FormSection>
          <FormSection title={t('ssh.section.organize')}>
            <div className="grid items-start gap-3 sm:grid-cols-2">
              <Field label={t('ssh.field.name')}>
                <Input value={f.name ?? ''} onChange={(e) => set('name', e.target.value)} placeholder={f.host || 'shop-prod'} maxLength={80} />
              </Field>
              <Field label={t('ssh.field.group')}>
                <Combobox value={f.group ?? ''} onChange={(v) => set('group', v)} options={groups.map((g) => ({ value: g }))} placeholder={t('ssh.optional')} maxLength={60} />
              </Field>
            </div>
            <Field label={t('ssh.field.color')} group>
              <div className="flex gap-2">
                {COLORS.map((c) => (
                  <button
                    key={c || 'none'}
                    type="button"
                    aria-label={c || t('ssh.noColor')}
                    aria-pressed={(f.color ?? '') === c}
                    className="size-6 rounded-full ring-offset-2 ring-offset-surface aria-pressed:ring-2 aria-pressed:ring-ring"
                    style={{ background: c || 'var(--surface-raised)' }}
                    onClick={() => set('color', c)}
                  />
                ))}
              </div>
            </Field>
            {envsOn && (
              <Field label={t('ssh.field.env')} group>
                <div className="flex items-center gap-2">
                  <div className="grow">
                    <Dropdown<string>
                      value={envs.some((e) => e.id === f.env) ? (f.env ?? '') : ''}
                      options={[{ value: '', label: t('ssh.env.none') }, ...envs.map((e) => ({ value: e.id, label: e.name, hint: e.warn ? t('ssh.env.warnHint') : undefined }))]}
                      onChange={(v) => {
                        set('env', v);
                        envFeature.markSeen();
                      }}
                      ariaLabel={t('ssh.field.env')}
                    />
                  </div>
                  {!envFeature.seen && <NewDot title={t('nav.newFeature')} />}
                  {api?.saveEnv && (
                    <Button
                      type="button"
                      variant="outline"
                      onClick={() => {
                        envFeature.markSeen();
                        setManaging(true);
                      }}
                    >
                      {t('ssh.env.manage')}
                    </Button>
                  )}
                </div>
                {f.color && f.env && <span className="text-xs text-text-muted">{t('ssh.env.colorNote')}</span>}
              </Field>
            )}
          </FormSection>
          <FormSection title={t('ssh.section.terminal')}>
            <Field label={t('ssh.field.startupDir')}>
              <Input dir="ltr" value={f.startupDir ?? ''} onChange={(e) => set('startupDir', e.target.value)} placeholder="/srv/envkit" spellCheck={false} />
            </Field>
            <Toggle label={t('ssh.field.followCwd')} checked={f.followCwd ?? true} onChange={(v) => set('followCwd', v)} />
            <Toggle label={t('ssh.field.shellIntegration')} checked={f.shellIntegration ?? true} onChange={(v) => set('shellIntegration', v)} />
            <p className="m-0 text-xs text-text-muted">{t('ssh.shellIntegrationNote')}</p>
            {statsOn && (
              <>
                <Toggle label={t('ssh.sys.field')} checked={f.serverStats ?? true} onChange={(v) => set('serverStats', v)} />
                <p className="m-0 text-xs text-text-muted">{t('ssh.sys.fieldHint')}</p>
              </>
            )}
          </FormSection>
          <FormSection title={t('ssh.section.ai')}>
            <div className="flex items-center gap-2">
              <Toggle
                label={t('ssh.ai.allowServer')}
                checked={f.aiAllowed ?? false}
                onChange={(v) => {
                  set('aiAllowed', v);
                  aiFeature.markSeen();
                }}
              />
              {!aiFeature.seen && <NewDot title={t('nav.newFeature')} />}
            </div>
            <p className="m-0 text-xs text-text-muted">{t('ssh.ai.allowServerNote')}</p>
            {f.aiAllowed && f.auth === 'password' && !saved && !password && <p className="m-0 text-xs text-warning">{t('ssh.ai.needsSavedPassword')}</p>}
          </FormSection>
          <FormFooter error={error}>
            <Button type="button" onClick={onClose}>
              {t('ssh.cancel')}
            </Button>
            <Button type="submit" variant="primary" busy={busy}>
              {t('ssh.save')}
            </Button>
          </FormFooter>
        </form>
      </Modal>
      {managing && <EnvManager envs={envs} onClose={() => setManaging(false)} onChanged={() => onEnvsChanged?.()} />}
    </>
  );
}
