import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Hint } from '@/components/ui/primitives';
import { Modal } from '@/components/ui/Modal';
import { Icon } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import type { ProjectConfigTaskInfo, ProjectTaskResult } from '../../../../shared/ipc';

/** Output kept on screen; the engine keeps its own capped tail for the result. */
const SCREEN_CAP = 200_000;

type Phase = 'confirm' | 'running' | 'done';

/**
 * Run one envkit.json task. Opens on the exact commands, folder and timeout —
 * nothing runs until the user clicks Run (the file comes from the repo, so it
 * is untrusted input). The commands shown are sent along, and the engine
 * refuses the run if the file changed in between. Output streams live; Stop
 * kills the running command's process tree. While a task runs the dialog stays
 * open (Stop first), so a run is never left without a way to see or stop it.
 */
export function ProjectTaskModal({
  site,
  task,
  root,
  onClose,
}: {
  site: string;
  task: ProjectConfigTaskInfo;
  root: string;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const [phase, setPhase] = useState<Phase>('confirm');
  const [output, setOutput] = useState('');
  const [result, setResult] = useState<ProjectTaskResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const outputRef = useRef<HTMLPreElement>(null);

  useEffect(
    () =>
      envkit.projectConfig.onTaskOutput((event) => {
        if (event.site !== site || event.task !== task.name) return;
        setOutput((prev) => {
          const next = prev + event.chunk;
          return next.length > SCREEN_CAP ? next.slice(next.length - SCREEN_CAP) : next;
        });
      }),
    [site, task.name],
  );

  useEffect(() => {
    const el = outputRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [output]);

  const run = async () => {
    setPhase('running');
    setOutput('');
    setError(null);
    try {
      setResult(await envkit.projectConfig.runTask(site, task.name, task.commands));
    } catch (err) {
      setError(err instanceof Error ? err.message.replace(/^Error invoking remote method '[^']+': (Error: )?/, '') : String(err));
    } finally {
      setPhase('done');
    }
  };

  const folder = task.cwd ? `${root}/${task.cwd}` : root;
  const status = error
    ? error
    : result
      ? result.ok
        ? t('siteDetail.projectConfig.taskModal.ok')
        : result.cancelled
          ? t('siteDetail.projectConfig.taskModal.cancelled')
          : t('siteDetail.projectConfig.taskModal.failed')
      : null;

  return (
    <Modal
      open
      onClose={() => {
        if (phase !== 'running') onClose();
      }}
      title={t('siteDetail.projectConfig.taskModal.title', { name: task.name })}
      className="max-w-2xl"
    >
      {task.description && <p className="mb-2 text-sm text-foreground">{task.description}</p>}
      <p className="mb-3 text-xs text-warning">{t('siteDetail.projectConfig.taskModal.warning')}</p>
      <div className="mb-3 rounded-lg border border-border/60 bg-surface/60 px-3 py-2" dir="ltr">
        <ol className="flex flex-col gap-1">
          {task.commands.map((command, i) => (
            <li key={i} className="break-all text-start font-mono text-xs text-foreground">
              $ {command}
            </li>
          ))}
        </ol>
      </div>
      <Hint className="mb-1">{t('siteDetail.projectConfig.taskModal.folder', { folder })}</Hint>
      <Hint className="mb-3">{t('siteDetail.projectConfig.taskModal.timeout', { seconds: task.timeout })}</Hint>

      {phase !== 'confirm' && (
        <pre
          ref={outputRef}
          dir="ltr"
          aria-live="polite"
          className="mb-3 max-h-72 overflow-auto whitespace-pre-wrap break-all rounded-lg border border-border/60 bg-background px-3 py-2 text-start font-mono text-xs text-foreground"
        >
          {output || (phase === 'running' ? t('siteDetail.projectConfig.taskModal.running') : '')}
        </pre>
      )}
      {status && (
        <p className={`mb-3 text-sm ${result?.ok ? 'text-success' : 'text-warning'}`} role="status">
          {status}
        </p>
      )}

      <div className="flex flex-wrap justify-end gap-2">
        {phase === 'confirm' && (
          <>
            <Button variant="ghost" onClick={onClose}>
              {t('siteDetail.projectConfig.cancel')}
            </Button>
            <Button variant="primary" onClick={() => void run()}>
              <Icon name="play" size={13} />
              {t('siteDetail.projectConfig.taskModal.run')}
            </Button>
          </>
        )}
        {phase === 'running' && (
          <Button variant="danger" onClick={() => void envkit.projectConfig.cancelTask(site, task.name)}>
            {t('siteDetail.projectConfig.taskModal.stop')}
          </Button>
        )}
        {phase === 'done' && (
          <>
            <Button variant="ghost" onClick={() => void run()}>
              {t('siteDetail.projectConfig.taskModal.runAgain')}
            </Button>
            <Button variant="primary" onClick={onClose}>
              {t('siteDetail.projectConfig.taskModal.close')}
            </Button>
          </>
        )}
      </div>
    </Modal>
  );
}
