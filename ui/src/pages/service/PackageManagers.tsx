import { useEffect, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import { Badge, Button, Empty, Hint, NewDot, StatusPill } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { prettifyError } from '@/lib/pretty-error';
import { useSeenFeature } from '@/lib/seen-feature';
import { useToast } from '@/lib/toast';

type PmStatus = Awaited<ReturnType<typeof envkit.node.pmStatus>>;
type PmTool = PmStatus['tools'][number];

const LABELS: Record<PmTool['id'], string> = { npm: 'npm', pnpm: 'pnpm', yarn: 'Yarn', bun: 'Bun' };

/**
 * npm / pnpm / Yarn / Bun for the active Node (Services → Node.js). pnpm and
 * Yarn install or update globally into that Node with its own npm; npm ships
 * with Node and Bun is its own runtime (Services → Bun).
 */
export function PackageManagers() {
  const { t } = useTranslation();
  const toast = useToast();
  const [status, setStatus] = useState<PmStatus | null>(null);
  const [busy, setBusy] = useState<'pnpm' | 'yarn' | null>(null);
  const [progress, setProgress] = useState('');
  const [addingPath, setAddingPath] = useState(false);
  const pathFeature = useSeenFeature('feat-node-pm-add-to-path');

  const reload = async () => {
    try {
      setStatus(await envkit.node.pmStatus());
    } catch {
      // leave the previous snapshot
    }
  };

  useEffect(() => {
    void reload();
  }, []);

  useEffect(() => envkit.node.onPmProgress(setProgress), []);

  const install = async (pm: 'pnpm' | 'yarn') => {
    setBusy(pm);
    setProgress('');
    try {
      const res = await envkit.node.pmInstall(pm);
      if (res.ok) toast.success(t('settings.node.pm.done', { name: LABELS[pm] }));
      else toast.error(res.output || t('settings.node.pm.failed', { name: LABELS[pm] }));
      await reload();
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy(null);
      setProgress('');
    }
  };

  const addToPath = async () => {
    pathFeature.markSeen();
    setAddingPath(true);
    try {
      setStatus(await envkit.node.pmAddToPath());
      toast.success(t('settings.node.pm.addedToPath'));
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setAddingPath(false);
    }
  };

  const sourceLabel = (tool: PmTool) =>
    tool.source === 'node'
      ? t('settings.node.pm.sourceNode')
      : tool.source === 'global'
        ? t('settings.node.pm.sourceGlobal')
        : tool.source === 'standalone'
          ? t('settings.node.pm.sourceStandalone')
          : tool.source === 'runtime'
            ? t('settings.node.pm.sourceRuntime')
            : '';

  return (
    <div className="flex flex-col gap-2">
      <h3 className="text-sm font-medium text-foreground">{t('settings.node.pm.title')}</h3>
      <Hint className="text-xs">{t('settings.node.pm.hint')}</Hint>
      {status == null ? (
        <p className="text-sm text-text-muted">{t('settings.node.pm.loading')}</p>
      ) : !status.nodeDir ? (
        <Empty>{t('settings.node.pm.noNode')}</Empty>
      ) : (
        <>
          <p className="text-xs text-text-muted">
            {t('settings.node.pm.activeNode')}{' '}
            <span className="font-mono text-text-secondary" dir="ltr" title={status.nodeDir}>
              {status.nodeVersion ? `v${status.nodeVersion}` : status.nodeDir}
            </span>
          </p>
          <div className="flex flex-col divide-y divide-border">
            {status.tools.map((tool) => {
              const managed = tool.id === 'pnpm' || tool.id === 'yarn';
              return (
                <div key={tool.id} className="flex items-center gap-3 py-2 text-sm">
                  <span className="min-w-16 font-medium">{LABELS[tool.id]}</span>
                  {tool.available ? (
                    <Badge tone="primary">
                      <span dir="ltr">{tool.version || t('settings.node.pm.versionUnknown')}</span>
                    </Badge>
                  ) : (
                    <StatusPill state="notSetUp">{t('settings.node.pm.notInstalled')}</StatusPill>
                  )}
                  <span className="min-w-0 flex-1 truncate text-xs text-text-muted" title={tool.path}>
                    {tool.available ? sourceLabel(tool) : tool.id === 'bun' ? t('settings.node.pm.bunHint') : ''}
                  </span>
                  {managed && tool.source !== 'standalone' && (
                    <Button
                      size="sm"
                      variant={tool.available ? 'ghost' : 'primary'}
                      busy={busy === tool.id}
                      disabled={busy !== null}
                      onClick={() => void install(tool.id as 'pnpm' | 'yarn')}
                    >
                      {busy === tool.id
                        ? t('settings.node.pm.installing')
                        : tool.available
                          ? t('settings.node.pm.update')
                          : t('settings.node.pm.install')}
                    </Button>
                  )}
                </div>
              );
            })}
          </div>
          {status.pmPath && !status.pmPath.onPath && (
            <div className="flex flex-wrap items-center gap-3 rounded-md border border-border bg-surface/40 px-3 py-2">
              <Hint className="min-w-0 flex-1 text-xs">
                <Trans
                  i18nKey={status.pmPath.addable ? 'settings.node.pm.notOnPath' : 'settings.node.pm.notOnPathPrefix'}
                  values={{ dir: status.pmPath.dir }}
                  components={{ path: <bdi dir="ltr" className="font-mono" />, code: <code dir="ltr" /> }}
                />
              </Hint>
              {status.pmPath.addable && (
                <Button size="sm" variant="primary" busy={addingPath} disabled={addingPath} onClick={() => void addToPath()}>
                  {t('settings.node.pm.addToPath')}
                  {!pathFeature.seen && <NewDot title={t('nav.newFeature')} />}
                </Button>
              )}
            </div>
          )}
          {busy && progress && (
            <p className="truncate font-mono rtl:text-right text-xs text-text-secondary" dir="ltr" title={progress}>
              {progress}
            </p>
          )}
        </>
      )}
    </div>
  );
}
