/**
 * Files → a server pane while its connection signs in: the host-key question, the password (or
 * passphrase) when none is saved, and why it failed. The words are the terminal tab's (ssh.*),
 * the answers go to the Files connection (files.answerHostKey, files.connect).
 */
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { FilesConnView } from '@shared/files';
import { Icon } from '@/components/Icon';
import { PasswordInput } from '@/components/ui/PasswordInput';
import { Button, Checkbox, Input, Spinner } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { targetLabel } from '@/lib/ssh';
import { refusedConnection, type LocalS3Service } from './s3-presets';
import { cn } from '@/lib/utils';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));

/** The jump host a state is about (null: the server itself, or no jump host). */
function jumpHop(st: FilesConnView['state']): { name: string; n: number; count: number } | null {
  if (typeof st.hop !== 'number' || !st.hopCount || st.hop >= st.hopCount - 1) return null;
  return { name: st.hopName ?? '', n: st.hop + 1, count: st.hopCount };
}

function HostKeyCard({ view }: { view: FilesConnView }) {
  const { t } = useTranslation();
  const hk = view.state.hostKey;
  const [typed, setTyped] = useState('');
  const [busy, setBusy] = useState(false);
  if (!hk) return null;
  const answer = async (trust: boolean, replace = false) => {
    setBusy(true);
    try {
      await envkit.files?.answerHostKey(view.conn, trust, replace);
    } finally {
      setBusy(false);
    }
  };
  const jump = jumpHop(view.state);
  // FTPS shows a TLS certificate, not an SSH host key: the same question in its own words.
  const cert = view.kind === 'ftp';
  const confirmWord = view.state.host ?? view.host;
  const where = view.state.host ? `${view.state.host.includes(':') ? `[${view.state.host}]` : view.state.host}:${view.state.port ?? 22}` : targetLabel(view);
  const id = `fhk-${view.sessionId}`;
  return (
    <div className="ssh-overlay" role="dialog" aria-modal="true" aria-labelledby={id}>
      <div className={cn('ssh-card', hk.changed && 'danger')}>
        <div className="ssh-card-head">
          <span className="ssh-card-ic" aria-hidden>
            <Icon name={hk.changed ? 'levelWarning' : 'shield'} size={18} />
          </span>
          <h3 id={id}>{hk.changed ? t(cert ? 'files.cert.changedTitle' : 'ssh.hostKey.changedTitle') : t('ssh.hostKey.newTitle')}</h3>
        </div>
        {jump && <p className="text-sm text-text-muted">{t('ssh.jump.hostKeyLabel', jump)}</p>}
        <p>{hk.changed ? t(cert ? 'files.cert.changedBody' : 'ssh.hostKey.changedBody', { host: where }) : t(cert ? 'files.cert.newBody' : 'ssh.hostKey.newBody', { host: where })}</p>
        <div className="ssh-fp">
          {hk.kind} {hk.fingerprint}
        </div>
        {hk.changed && (
          <>
            {hk.old?.map((o) => (
              <div key={o} className="ssh-fp opacity-70">
                {t('ssh.hostKey.was')} {o}
              </div>
            ))}
            {hk.removeHint && <p className="ssh-mono text-xs">{t('ssh.hostKey.removeHint', { cmd: hk.removeHint })}</p>}
            <label className="flex flex-col gap-1.5 text-sm">
              <span>{t(cert ? 'files.cert.typeHost' : 'ssh.hostKey.typeHost', { host: confirmWord })}</span>
              <Input dir="ltr" value={typed} onChange={(e) => setTyped(e.target.value)} spellCheck={false} />
            </label>
          </>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          <Button onClick={() => void answer(false)} disabled={busy}>
            {t('ssh.cancel')}
          </Button>
          {hk.changed ? (
            <Button variant="danger" busy={busy} disabled={typed.trim() !== confirmWord} onClick={() => void answer(true, true)}>
              {t(cert ? 'files.cert.replace' : 'ssh.hostKey.replace')}
            </Button>
          ) : (
            <Button variant="primary" busy={busy} onClick={() => void answer(true)}>
              {t('ssh.hostKey.trust')}
            </Button>
          )}
        </div>
      </div>
    </div>
  );
}

/** Failed or closed: why, and Connect again (asking for the password or passphrase when that was the reason). */
const LOCAL_S3_NAME: Record<LocalS3Service, string> = { minio: 'MinIO', silo: 'SILO' };

function DownCard({ view, localService }: { view: FilesConnView; localService?: LocalS3Service }) {
  const { t } = useTranslation();
  const [secret, setSecret] = useState('');
  const [save, setSave] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const code = view.state.code;
  const needs = code === 'needPassword' || code === 'badPassword' ? 'password' : code === 'needPassphrase' ? 'passphrase' : null;
  const jump = jumpHop(view.state);
  const hop = typeof view.state.hop === 'number' ? view.state.hop : undefined;
  const again = async () => {
    setBusy(true);
    setError(null);
    try {
      await envkit.files?.connect(view.sessionId, needs ? { [needs]: secret, save, ...(hop !== undefined ? { hop } : {}) } : undefined);
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };
  const failed = view.state.phase === 'failed';
  const id = `fpw-${view.sessionId}`;
  // EnvKit's own MinIO / SILO refused the connection: it isn't running. Offer to start it.
  const stopped = !!localService && failed && refusedConnection(view.state.reason);
  const startService = async () => {
    if (!localService) return;
    setBusy(true);
    setError(null);
    try {
      await envkit.service.start(localService);
      await envkit.files?.connect(view.sessionId);
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };
  if (stopped && localService) {
    const name = LOCAL_S3_NAME[localService];
    return (
      <div className="fv-pane-msg" role="status">
        <span className="ssh-cd off" aria-hidden />
        <p className="m-0 font-medium text-foreground">{t('files.store.localDown', { name })}</p>
        {error && <p className="m-0 text-danger">{error}</p>}
        <div className="flex flex-wrap justify-center gap-2">
          <Button size="sm" variant="primary" busy={busy} onClick={() => void startService()}>
            {t('dashboard.services.startName', { name })}
          </Button>
          <Button size="sm" disabled={busy} onClick={() => void again()}>
            {t('files.connectAgain')}
          </Button>
        </div>
      </div>
    );
  }
  if (!needs) {
    return (
      <div className="fv-pane-msg" role="status">
        <span className={cn('ssh-cd', failed ? 'bad' : 'off')} aria-hidden />
        <p className="m-0 font-medium text-foreground">{failed ? t('ssh.failedTitle') : t('ssh.closedTitle')}</p>
        {view.state.reason && <p className="m-0 max-w-[46ch] text-text-secondary">{view.state.reason}</p>}
        {error && <p className="m-0 text-danger">{error}</p>}
        <Button size="sm" variant="primary" busy={busy} onClick={() => void again()}>
          {t('files.connectAgain')}
        </Button>
      </div>
    );
  }
  return (
    <div className="ssh-overlay" role="dialog" aria-modal="true" aria-labelledby={id}>
      <form
        className="ssh-card"
        onSubmit={(e) => {
          e.preventDefault();
          void again();
        }}
      >
        <div className="ssh-card-head">
          <span className="ssh-card-ic" aria-hidden>
            <Icon name="lock" size={18} />
          </span>
          <h3 id={id}>{jump ? (needs === 'password' ? t('ssh.jump.passwordFor', { name: jump.name }) : t('ssh.jump.passphraseFor', { name: jump.name })) : needs === 'password' ? t('ssh.passwordTitle', { host: targetLabel(view) }) : t('ssh.passphraseTitle')}</h3>
        </div>
        {code === 'badPassword' && <p className="text-danger">{view.state.reason}</p>}
        <PasswordInput autoFocus value={secret} onChange={(e) => setSecret(e.target.value)} autoComplete="off" aria-label={needs === 'password' ? t('ssh.field.password') : t('ssh.field.passphrase')} />
        <label className="flex items-center gap-2 text-sm">
          <Checkbox checked={save} onChange={(e) => setSave(e.target.checked)} />
          {t('ssh.saveSecret')}
        </label>
        {error && <p className="text-danger">{error}</p>}
        <div className="flex flex-wrap justify-end gap-2">
          <Button type="submit" variant="primary" busy={busy} disabled={!secret}>
            {t('ssh.connect')}
          </Button>
        </div>
      </form>
    </div>
  );
}

/** What a server pane shows instead of its files while it isn't connected (null: connected). */
export function ConnectState({ view, localService }: { view: FilesConnView; localService?: LocalS3Service }) {
  const { t } = useTranslation();
  const phase = view.state.phase;
  if (phase === 'connected') return null;
  if (phase === 'hostKey') return <HostKeyCard key={view.state.hostKey?.fingerprint} view={view} />;
  if (phase === 'failed' || phase === 'closed') return <DownCard view={view} localService={localService} />;
  const jump = jumpHop(view.state);
  return (
    <div className="fv-pane-msg" role="status" aria-live="polite">
      <Spinner />
      <p className="m-0 text-text-secondary">{phase === 'authenticating' ? t('ssh.phase.authenticating') : t('files.connecting', { name: view.name })}</p>
      {jump && <p className="m-0 text-xs text-text-muted">{t('ssh.jump.via', { name: jump.name })}</p>}
    </div>
  );
}
