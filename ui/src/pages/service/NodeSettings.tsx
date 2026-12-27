import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Badge, Button, Empty, Hint, Input, Spinner } from '@/components/ui/primitives';
import { ConfirmModal } from '@/components/ConfirmModal';
import { envkit } from '@/lib/envkit';
import { prettifyError } from '@/lib/pretty-error';
import { useToast } from '@/lib/toast';
import { PackageManagers } from './PackageManagers';

type NvmStatus = Awaited<ReturnType<typeof envkit.node.nvmStatus>>;

/**
 * Services → Node.js → Settings on Windows. EnvKit's own Node versions live on the Versions tab like
 * any other service's; here are the package managers, and nvm-windows for those who use it.
 */
export function NodeSettings() {
  return (
    <div className="flex flex-col gap-6">
      <PackageManagers />
      <NvmSection />
    </div>
  );
}

/** nvm-windows: optional, the terminals' own way to switch Node. Self-contained state + actions. */
export function NvmSection() {
  const { t } = useTranslation();
  const toast = useToast();
  const [nvm, setNvm] = useState<NvmStatus | null>(null);
  const [available, setAvailable] = useState<{ version: string; lts: boolean }[] | null>(null);
  const [installVer, setInstallVer] = useState('');
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState('');
  // The version waiting on the uninstall confirmation, if any.
  const [uninstallVersion, setUninstallVersion] = useState<string | null>(null);

  const reload = async () => {
    try {
      setNvm(await envkit.node.nvmStatus());
    } catch {
      // ignore — leave previous state
    }
  };

  useEffect(() => {
    void reload();
  }, []);

  // Stream live progress lines from `nvm install` so the action isn't a silent spinner.
  useEffect(() => envkit.node.onNvmProgress(setProgress), []);

  const run = async (label: string, fn: () => Promise<{ ok: boolean; output: string }>) => {
    setBusy(true);
    setProgress('');
    try {
      const res = await fn();
      if (!res.ok) toast.error(res.output || `${label} failed`);
      else toast.success(label);
      await reload();
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy(false);
      setProgress('');
    }
  };

  return (
    <section className="border-t border-border/60 pt-5">
      <h3 className="mb-1 text-sm font-semibold text-foreground">nvm-windows</h3>
      {nvm?.installed && <Hint>{t('settings.node.hint')}</Hint>}
      {nvm == null ? (
        <p className="mt-3 text-sm text-text-muted">{t('settings.node.loading')}</p>
      ) : !nvm.installed ? (
        <div>
          <Hint>{t('settings.node.optional')}</Hint>
          <Button
            className="mt-3"
            size="sm"
            disabled={busy}
            onClick={() => run(t('settings.node.installSelf'), () => envkit.node.nvmInstallSelf())}
          >
            {busy ? t('settings.node.installingSelf') : t('settings.node.installSelf')}
          </Button>
          <Hint className="mt-1">{t('settings.node.installSelfHint')}</Hint>
        </div>
      ) : (
        <>
          <div className="mt-3">
            <p className="text-sm text-text-secondary">{t('settings.node.installed')}</p>
            <div className="mt-2 flex flex-col gap-1.5">
              {nvm.installedVersions.length === 0 ? (
                <Empty>{t('ux2.node.noVersions')}</Empty>
              ) : (
                nvm.installedVersions.map((v) => (
                  <div key={v} className="flex items-center gap-3 text-sm">
                    <span className="min-w-24 font-mono">{v}</span>
                    {nvm.current === v ? (
                      <span className="text-xs text-success">{t('settings.node.current')}</span>
                    ) : (
                      <>
                        <Button
                          size="sm"
                          disabled={busy}
                          onClick={() => run(`nvm use ${v}`, () => envkit.node.nvmUse(v))}
                        >
                          {t('settings.node.use')}
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          disabled={busy}
                          onClick={() => setUninstallVersion(v)}
                        >
                          {t('settings.node.uninstall')}
                        </Button>
                      </>
                    )}
                  </div>
                ))
              )}
            </div>
          </div>

          <div className="mt-4 flex items-center gap-2">
            <Input
              controlSize="sm"
              className="max-w-40"
              value={installVer}
              placeholder={t('settings.node.installPlaceholder')}
              onChange={(e) => setInstallVer(e.target.value)}
            />
            <Button
              size="sm"
              variant="primary"
              disabled={busy || !installVer.trim()}
              onClick={() =>
                run(`nvm install ${installVer.trim()}`, () =>
                  envkit.node.nvmInstall(installVer.trim()),
                )
              }
            >
              {busy ? t('settings.node.installing') : t('settings.node.install')}
            </Button>
            {busy && (
              <span className="flex min-w-0 items-center gap-2 text-xs text-text-secondary">
                <Spinner className="size-3.5 shrink-0 text-primary" />
                <span className="max-w-64 truncate font-mono" title={progress}>
                  {progress || t('settings.node.installing')}
                </span>
              </span>
            )}
            <Button
              size="sm"
              disabled={busy}
              onClick={async () => {
                setBusy(true);
                try {
                  setAvailable(await envkit.node.nvmAvailable());
                } finally {
                  setBusy(false);
                }
              }}
            >
              {t('settings.node.refresh')}
            </Button>
          </div>

          {available && (
            <div className="mt-3">
              <p className="text-sm text-text-secondary">{t('settings.node.available')}</p>
              <div className="mt-2 flex flex-wrap gap-1.5">
                {available.slice(0, 30).map((v) => (
                  <button
                    key={v.version}
                    type="button"
                    className="inline-flex items-center gap-1 rounded border border-border px-2 py-0.5 font-mono text-xs text-text-secondary transition-colors hover:bg-surface hover:text-foreground"
                    onClick={() => setInstallVer(v.version)}
                  >
                    {v.version}
                    {v.lts && (
                      <Badge tone="success">{t('settings.node.lts')}</Badge>
                    )}
                  </button>
                ))}
              </div>
            </div>
          )}
        </>
      )}
      <ConfirmModal
        open={uninstallVersion !== null}
        onClose={() => setUninstallVersion(null)}
        onConfirm={() => {
          const v = uninstallVersion;
          if (v) void run(`nvm uninstall ${v}`, () => envkit.node.nvmUninstall(v));
        }}
        title={t('ux2.node.uninstallTitle', { version: uninstallVersion ?? '' })}
        message={t('settings.node.uninstallConfirm', { version: uninstallVersion ?? '' })}
        confirmLabel={t('settings.node.uninstall')}
      />
    </section>
  );
}
