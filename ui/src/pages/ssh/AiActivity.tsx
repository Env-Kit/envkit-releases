/**
 * Servers → SSH → a server's ⋯ → AI activity: what AI tools did on it over MCP (envkit-core
 * ssh/ai.rs keeps the list in <data>/ssh/ai-activity.jsonl), newest first: when, which tool,
 * the command or path, how it ended and how long it took. Refused calls are listed too.
 */
import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { SshAiActivityEntry } from '@shared/ssh';
import { Modal } from '@/components/ui/Modal';
import { Button } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { cn } from '@/lib/utils';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));

/** How a call ended, as a short word and a tone. */
export function activityOutcome(e: SshAiActivityEntry): { key: string; tone: 'ok' | 'warn' | 'bad'; exit?: number } {
  if (!e.ok) return { key: e.code === 'AI_SSH_OFF' || e.code === 'NOT_ALLOWED' || e.code === 'HOST_KEY_UNKNOWN' || e.code === 'HOST_KEY_CHANGED' || e.code === 'NEEDS_USER' ? 'ssh.ai.refused' : 'ssh.ai.failed', tone: 'bad' };
  if (e.timedOut) return { key: 'ssh.ai.timedOut', tone: 'warn' };
  if (e.tool === 'ssh_run' && typeof e.exitCode === 'number') return { key: 'ssh.ai.exit', tone: e.exitCode === 0 ? 'ok' : 'warn', exit: e.exitCode };
  return { key: 'ssh.ai.done', tone: 'ok' };
}

export function AiActivity({ server, onClose }: { server: { id: string; name: string }; onClose: () => void }) {
  const { t, i18n } = useTranslation();
  const [entries, setEntries] = useState<SshAiActivityEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    envkit.ssh
      ?.aiActivity(server.id, 200)
      .then((r) => live && setEntries(r.entries))
      .catch((e) => live && setError(errText(e)));
    return () => {
      live = false;
    };
  }, [server.id]);

  const when = (at: string) => {
    const d = new Date(at);
    return Number.isNaN(d.getTime()) ? at : d.toLocaleString(i18n.language, { dateStyle: 'medium', timeStyle: 'medium' });
  };

  return (
    <Modal open onClose={onClose} title={t('ssh.ai.activityTitle', { name: server.name })} guardChanges={false}>
      <div className="flex flex-col gap-3">
        <p className="m-0 text-sm text-text-secondary">{t('ssh.ai.activityBody')}</p>
        {error && (
          <p role="alert" className="m-0 text-sm text-danger">
            {error}
          </p>
        )}
        {entries && entries.length === 0 && <p className="m-0 text-sm text-text-muted">{t('ssh.ai.activityEmpty')}</p>}
        {entries && entries.length > 0 && (
          <ul className="m-0 flex max-h-[60vh] list-none flex-col gap-1.5 overflow-y-auto p-0" aria-label={t('ssh.ai.activity')}>
            {entries.map((e, i) => {
              const o = activityOutcome(e);
              return (
                <li key={`${e.at}-${i}`} className="flex flex-col gap-1 rounded-lg border border-border bg-surface/40 px-3 py-2">
                  <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
                    <span className="text-text-secondary">{when(e.at)}</span>
                    <span className="font-medium text-foreground">{t(`ssh.ai.tool.${e.tool}`)}</span>
                    <span className={cn('ms-auto', o.tone === 'ok' ? 'text-success' : o.tone === 'warn' ? 'text-warning' : 'text-danger')}>{t(o.key, { code: o.exit })}</span>
                    <span className="text-text-muted" dir="ltr">
                      {t('ssh.ai.ms', { ms: e.durationMs })}
                    </span>
                  </div>
                  {e.detail && (
                    <code dir="ltr" className="block truncate text-start font-mono text-xs text-foreground" title={e.detail}>
                      {e.detail}
                    </code>
                  )}
                  {!e.ok && e.error && <span className="text-xs text-text-secondary">{e.error}</span>}
                </li>
              );
            })}
          </ul>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          <Button onClick={onClose}>{t('ssh.ai.close')}</Button>
        </div>
      </div>
    </Modal>
  );
}
