import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Empty, Hint, Section, StatusPill } from '@/components/ui/primitives';
import { errorMessage } from '@/lib/error-text';
import { ActionBar } from '@/components/ui/ActionBar';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';
import { useVisibilityPausedInterval } from '@/lib/use-visibility-paused-interval';
import type { ScriptRunInfo, SiteScriptsInfo } from '@shared/ipc';

/** Output/status poll while a run is live (paused when the window is hidden). */
const RUN_POLL_MS = 1000;

/**
 * package.json scripts for a site. Run starts a script inside the app (status,
 * Stop, and its output below the list); the terminal button still opens it in
 * a terminal at the site folder. Both use the site's Node and package manager.
 * The dev script keeps routing to the dev-server terminal (EnvKit manages the
 * dev server itself). Hidden when the site has no package.json. `initialOutput`
 * pre-selects a run's output (Sites list → dev output links here).
 */
export function ScriptsSection({ name, initialOutput }: { name: string; initialOutput?: string }) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const toast = useToast();
  const [info, setInfo] = useState<SiteScriptsInfo | null>(null);
  const [runs, setRuns] = useState<ScriptRunInfo[]>([]);
  const [loadError, setLoadError] = useState<string | null>(null);
  // Opened from the Sites list's dev output: that run's output starts open.
  const [selected, setSelected] = useState<string | null>(initialOutput ?? null);
  const [output, setOutput] = useState('');

  const reload = useCallback(async () => {
    try {
      setInfo(await envkit.site.scripts(name));
      setLoadError(null);
    } catch (e) {
      setInfo(null);
      setLoadError(errorMessage(e));
    }
  }, [name]);

  const refreshRuns = useCallback(async () => {
    try {
      setRuns(await envkit.site.scriptRuns(name));
      if (selected) setOutput((await envkit.site.scriptRunOutput(name, selected))?.text ?? '');
    } catch {
      // keep the last snapshot
    }
  }, [name, selected]);

  useEffect(() => {
    void reload();
  }, [reload]);

  useEffect(() => {
    void refreshRuns();
  }, [refreshRuns]);

  const anyRunning = runs.some((r) => r.state === 'running');
  useVisibilityPausedInterval(
    () => {
      if (anyRunning) void refreshRuns();
    },
    anyRunning ? RUN_POLL_MS : 60_000,
  );

  if (loadError) {
    return (
      <Empty
        tone="danger"
        action={
          <Button size="sm" variant="outline" onClick={() => void reload()}>
            {t('common.retry')}
          </Button>
        }
      >
        {t('common.loadFailed', { reason: loadError })}
      </Empty>
    );
  }
  // As a tab of its own the section must say why it is empty (it used to be one card among others).
  if (!info?.hasPackageJson) return <Empty>{t('siteDetail.scripts.none')}</Empty>;

  const opened = (command: string) => t('siteDetail.scripts.opened', { command });
  const runOf = (script: string) => runs.find((r) => r.script === script);

  const install = () =>
    runAction({
      key: `scripts-install-${name}`,
      label: t('siteDetail.scripts.install'),
      startToast: false,
      successMessage: opened(info.installCommand),
      run: () => envkit.site.installDeps(name),
      // Re-read package.json: a removed file hides the section.
    }).finally(() => void reload());

  const openInTerminal = (script: string) =>
    runAction({
      key: `scripts-terminal-${name}-${script}`,
      label: t('siteDetail.scripts.runScript', { name: script }),
      startToast: false,
      successToast: false,
      run: async () => {
        if (script === info.devScript) {
          // Stops EnvKit's managed dev server first so the ports don't clash.
          await envkit.site.devTerminal(name);
        } else {
          const { command } = await envkit.site.runScript(name, script);
          toast.success(opened(command));
        }
      },
      // Re-read package.json: it may have changed since the section loaded.
    }).finally(() => void reload());

  const start = (script: string) =>
    runAction({
      key: `scripts-run-${name}-${script}`,
      label: t('siteDetail.scripts.runScript', { name: script }),
      startToast: false,
      successToast: false,
      run: async () => {
        await envkit.site.startScriptRun(name, script);
        setOutput('');
        setSelected(script);
      },
    }).finally(() => {
      void reload();
      void refreshRuns();
    });

  const stop = (script: string) =>
    runAction({
      key: `scripts-stop-${name}-${script}`,
      label: t('siteDetail.scripts.stop'),
      startToast: false,
      successToast: false,
      run: async () => {
        await envkit.site.stopScriptRun(name, script);
      },
    }).finally(() => void refreshRuns());

  const clear = async (script: string) => {
    await envkit.site.clearScriptRun(name, script);
    setSelected(null);
    setOutput('');
    void refreshRuns();
  };

  const selectedRun = selected ? runOf(selected) : undefined;

  return (
    <Section title={t('siteDetail.scripts.title')}>
      <ActionBar
        label={t('siteDetail.scripts.title')}
        className="mb-3"
        items={[
          {
            id: 'install',
            label: t('siteDetail.scripts.install'),
            hint: info.installCommand,
            icon: 'download',
            variant: 'primary',
            priority: 2,
            busy: isBusy(`scripts-install-${name}`),
            disabled: !info.valid,
            onSelect: () => void install(),
          },
          {
            id: 'terminal',
            label: t('siteDetail.openTerminal'),
            icon: 'terminal',
            priority: 1,
            onSelect: () =>
              void runAction({
                key: `terminal-${name}`,
                successToast: false,
                run: () => envkit.site.terminal(name),
              }),
          },
        ]}
      />
      <Hint>{t('siteDetail.scripts.hint', { runner: info.runner })}</Hint>

      {!info.valid ? (
        <p className="mt-3 text-sm text-warning">{t('siteDetail.scripts.invalid')}</p>
      ) : info.scripts.length === 0 ? (
        <p className="mt-3 text-sm text-text-muted">{t('siteDetail.scripts.empty')}</p>
      ) : (
        <ul className="mt-3 flex max-h-96 flex-col divide-y divide-border/60 overflow-y-auto">
          {info.scripts.map((s) => {
            const isDev = s.name === info.devScript;
            const run = runOf(s.name);
            const running = run?.state === 'running';
            return (
              <li
                key={s.name}
                title={s.runnable ? undefined : t('siteDetail.scripts.unsafe')}
                className="flex items-center gap-3 px-1 py-1.5"
              >
                <span className="shrink-0 font-mono text-sm font-medium text-foreground">{s.name}</span>
                <span
                  className="min-w-0 flex-1 truncate font-mono text-xs text-text-muted"
                  title={s.command}
                >
                  {s.command}
                </span>
                {isDev && (
                  <span className="shrink-0 text-xs text-text-secondary">
                    {t('siteDetail.scripts.devServer')}
                  </span>
                )}
                {run && <RunBadge run={run} />}
                {run && (
                  <Button
                    size="sm"
                    variant="ghost"
                    className="shrink-0"
                    aria-pressed={selected === s.name}
                    aria-label={t('siteDetail.scripts.showOutput', { name: s.name })}
                    title={t('siteDetail.scripts.showOutput', { name: s.name })}
                    onClick={() => {
                      setOutput('');
                      setSelected(selected === s.name ? null : s.name);
                    }}
                  >
                    <Icon name="log" size={13} />
                  </Button>
                )}
                {isDev ? (
                  <Button
                    size="sm"
                    variant="ghost"
                    className="shrink-0"
                    disabled={!s.runnable}
                    title={t('siteDetail.scripts.devServerHint')}
                    aria-label={t('siteDetail.scripts.runScript', { name: s.name })}
                    onClick={() => void openInTerminal(s.name)}
                  >
                    <Icon name="terminal" size={13} />
                    {t('siteDetail.scripts.run')}
                  </Button>
                ) : (
                  <>
                    <Button
                      size="sm"
                      variant="ghost"
                      className="shrink-0"
                      disabled={!s.runnable || running}
                      title={t('siteDetail.scripts.openInTerminal')}
                      aria-label={t('siteDetail.scripts.openInTerminal')}
                      onClick={() => void openInTerminal(s.name)}
                    >
                      <Icon name="terminal" size={13} />
                    </Button>
                    {running ? (
                      <Button
                        size="sm"
                        variant="danger"
                        className="shrink-0"
                        busy={isBusy(`scripts-stop-${name}-${s.name}`)}
                        aria-label={t('siteDetail.scripts.stopScript', { name: s.name })}
                        onClick={() => void stop(s.name)}
                      >
                        <Icon name="stop" size={13} />
                        {t('siteDetail.scripts.stop')}
                      </Button>
                    ) : (
                      <Button
                        size="sm"
                        variant="ghost"
                        className="shrink-0"
                        disabled={!s.runnable}
                        busy={isBusy(`scripts-run-${name}-${s.name}`)}
                        aria-label={t('siteDetail.scripts.runScript', { name: s.name })}
                        onClick={() => void start(s.name)}
                      >
                        <Icon name="play" size={13} />
                        {t('siteDetail.scripts.run')}
                      </Button>
                    )}
                  </>
                )}
              </li>
            );
          })}
        </ul>
      )}

      {selected && selectedRun && (
        <ScriptOutput
          title={t('siteDetail.scripts.outputTitle', { name: selected })}
          text={output}
          live={selectedRun.state === 'running'}
          clearLabel={t('siteDetail.scripts.clear')}
          closeLabel={t('siteDetail.scripts.closeOutput')}
          onClear={() => void clear(selected)}
          onClose={() => setSelected(null)}
        />
      )}
    </Section>
  );
}

function RunBadge({ run }: { run: ScriptRunInfo }) {
  const { t } = useTranslation();
  if (run.state === 'running') {
    return (
      <StatusPill state="running" pulse className="shrink-0">
        {t('siteDetail.scripts.state.running')}
      </StatusPill>
    );
  }
  if (run.state === 'exited') {
    return (
      <StatusPill state="ready" className="shrink-0">
        {t('siteDetail.scripts.state.done')}
      </StatusPill>
    );
  }
  if (run.state === 'stopped') {
    return (
      <StatusPill state="stopped" className="shrink-0">
        {t('siteDetail.scripts.state.stopped')}
      </StatusPill>
    );
  }
  return (
    <StatusPill state="error" className="shrink-0">
      {run.exitCode === null
        ? t('siteDetail.scripts.state.failed')
        : t('siteDetail.scripts.state.failedCode', { code: run.exitCode })}
    </StatusPill>
  );
}

/** The selected run's output; follows the end unless the user scrolled up. */
function ScriptOutput({
  title,
  text,
  live,
  clearLabel,
  closeLabel,
  onClear,
  onClose,
}: {
  title: string;
  text: string;
  live: boolean;
  clearLabel: string;
  closeLabel: string;
  onClear: () => void;
  onClose: () => void;
}) {
  const ref = useRef<HTMLPreElement>(null);
  const follow = useRef(true);

  useLayoutEffect(() => {
    const el = ref.current;
    if (el && follow.current) el.scrollTop = el.scrollHeight;
  }, [text]);

  return (
    <div className="mt-3 overflow-hidden rounded-lg border border-border/60 bg-background/60">
      <div className="flex items-center gap-2 border-b border-border/60 px-3 py-1.5">
        <span className="min-w-0 flex-1 truncate text-xs font-medium text-text-secondary">{title}</span>
        {!live && (
          <Button size="sm" variant="ghost" onClick={onClear}>
            <Icon name="clear" size={13} />
            {clearLabel}
          </Button>
        )}
        <Button size="sm" variant="ghost" aria-label={closeLabel} title={closeLabel} onClick={onClose}>
          <Icon name="dismiss" size={13} />
        </Button>
      </div>
      <pre
        ref={ref}
        dir="ltr"
        onScroll={(e) => {
          const el = e.currentTarget;
          follow.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
        }}
        className="max-h-72 overflow-auto whitespace-pre-wrap break-words px-3 py-2 font-mono text-xs leading-relaxed text-foreground"
      >
        {text}
      </pre>
    </div>
  );
}
