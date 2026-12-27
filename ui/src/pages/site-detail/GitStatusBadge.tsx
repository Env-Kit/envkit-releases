import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Badge, Button, StatusPill, type StatusState } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import type { SiteGitStatus } from '@shared/ipc';

/** Live-refresh interval for the git status; paused while the window is hidden. */
const POLL_MS = 5000;

/**
 * Real-time git/GitHub status for a site, shown in the SiteDetail header. Polls
 * the (cheap, filesystem-only) `site.gitStatus` IPC every few seconds and pauses
 * when the window is hidden (CPU rule: nothing polls while not visible). Renders
 * nothing when the project isn't a git repo.
 */
export function GitStatusBadge({ name }: { name: string }) {
  const { t } = useTranslation();
  const [status, setStatus] = useState<SiteGitStatus | null>(null);

  useEffect(() => {
    let alive = true;
    let timer: number | undefined;

    const refresh = async () => {
      try {
        const s = await envkit.site.gitStatus(name);
        if (alive) setStatus(s);
      } catch {
        if (alive) setStatus(null);
      }
    };

    const start = () => {
      if (timer !== undefined) return;
      void refresh();
      timer = window.setInterval(() => void refresh(), POLL_MS);
    };
    const stop = () => {
      if (timer === undefined) return;
      window.clearInterval(timer);
      timer = undefined;
    };
    const onVisibility = () => (document.hidden ? stop() : start());

    if (!document.hidden) start();
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      alive = false;
      stop();
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [name]);

  if (!status?.isRepo) return null;

  const branch = status.branch || status.localSha?.slice(0, 7) || 'detached';
  const sync = status.sync;
  const syncState: StatusState = sync === 'synced' ? 'running' : sync === 'out-of-sync' ? 'starting' : 'muted';
  const syncLabel =
    sync === 'synced'
      ? t('siteDetail.git.synced')
      : sync === 'out-of-sync'
        ? t('siteDetail.git.outOfSync')
        : t('siteDetail.git.noUpstream');

  return (
    <>
      {status.github ? (
        <Button
          size="sm"
          title={status.github.url}
          onClick={() => void envkit.shell.openExternal(status.github!.url)}
          className="min-w-0 max-w-full"
        >
          <Icon name="github" size={13} />
          <span className="max-w-[16rem] truncate">
            {status.github.owner}/{status.github.repo}
          </span>
          <Icon name="external" size={11} />
        </Button>
      ) : (
        status.remoteUrl && (
          <Badge tone="muted">
            <Icon name="gitBranch" size={12} />
            <span className="ms-1">{t('siteDetail.git.repo')}</span>
          </Badge>
        )
      )}
      <Badge tone="primary">
        <Icon name="gitBranch" size={12} />
        <span className="ms-1 max-w-[12rem] truncate">{branch}</span>
      </Badge>
      <StatusPill state={syncState}>{syncLabel}</StatusPill>
    </>
  );
}
