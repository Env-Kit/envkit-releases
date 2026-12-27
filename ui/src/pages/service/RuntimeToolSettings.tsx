import { useEffect, useState, type ReactNode } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import type { RuntimeToolInfoSnapshot } from '@shared/ipc';
import { Button, Callout, Empty, Hint, IconButton, Toggle } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { prettifyError } from '@/lib/pretty-error';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { copyText } from '@/lib/clipboard';
import { useSeenFeature } from '@/lib/seen-feature';

/** Same id as the Services card's dot (Services.tsx NEW_SERVICE_FEATURES). */
const JAVA_FEATURE_ID = 'feat-services-java';

type ToolId = 'go' | 'bun' | 'deno' | 'rust' | 'java';

/** The version check as the user would type it (Rust runs rustc and cargo). */
function checkCommand(id: ToolId): string {
  if (id === 'go') return 'go version';
  if (id === 'rust') return 'rustc --version && cargo --version';
  if (id === 'java') return 'java --version';
  return `${id} --version`;
}

function Row({ label, value, actions }: { label: string; value: string; actions?: ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-3 py-1.5">
      <span className="shrink-0 text-xs text-text-muted">{label}</span>
      <div className="flex min-w-0 items-center gap-1">
        <span className="truncate font-mono text-sm" dir="ltr" title={value}>
          {value || '—'}
        </span>
        {actions}
      </div>
    </div>
  );
}

/** Shared panel for the PATH-only runtimes: where it lives, whether it is on PATH, and a live version check. */
export function RuntimeToolSettings({ id }: { id: ToolId }) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  const [info, setInfo] = useState<RuntimeToolInfoSnapshot | null>(null);
  const [probe, setProbe] = useState<{ ok: boolean; text: string } | null>(null);
  const [probing, setProbing] = useState(false);
  const { markSeen } = useSeenFeature(JAVA_FEATURE_ID);

  // Opening Services → Java counts as seeing it: the card's dot goes.
  useEffect(() => {
    if (id === 'java') markSeen();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id]);

  const load = async () => setInfo(await envkit.runtimeTool.info(id));
  useEffect(() => {
    void load();
    setProbe(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id]);

  if (!info) return <Empty>{t('svcForms.runtime.loading')}</Empty>;

  const copy = (value: string) =>
    runAction({
      key: `runtime-copy-${id}`,
      successToast: false,
      run: async () => {
        if (await copyText(value)) {
          toast.success(t('svcForms.runtime.copied'));
        } else {
          toast.error(t('dbEnv.copyFailed'), { reported: false });
        }
      },
    });

  const openFolder = () =>
    runAction({
      key: `runtime-open-${id}`,
      successToast: false,
      run: () => envkit.settings.openPath(info.installDir),
    });

  const check = () => {
    setProbing(true);
    void runAction({
      key: `runtime-probe-${id}`,
      successToast: false,
      errorToast: false,
      run: async () => {
        try {
          setProbe({ ok: true, text: await envkit.runtimeTool.probe(id) });
        } catch (err) {
          setProbe({ ok: false, text: prettifyError(err) });
        }
      },
    }).finally(() => setProbing(false));
  };

  const setOnPath = (onPath: boolean) =>
    runAction({
      key: `runtime-path-${id}`,
      label: t('svcForms.runtime.pathLabel'),
      global: true,
      successToast: false,
      run: async () => {
        setInfo(await envkit.runtimeTool.setOnPath(id, onPath));
        await refresh();
        toast.success(onPath ? t('svcForms.runtime.pathAdded') : t('svcForms.runtime.pathRemoved'));
      },
    });

  const name = t(`svcForms.runtime.names.${id}`);
  const cmd = checkCommand(id);

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-col gap-2">
        <div className="flex items-center justify-between gap-2">
          <h3 className="text-sm font-semibold text-foreground">{t('svcForms.runtime.install')}</h3>
          <Button size="sm" onClick={openFolder} disabled={!info.installDir}>
            <Icon name="folder" />
            {t('svcForms.runtime.openFolder')}
          </Button>
        </div>
        <div className="rounded-md border border-border bg-surface/40 px-3 py-1">
          <Row label={t('svcForms.runtime.version')} value={info.version} />
          <Row
            label={t('svcForms.runtime.binary')}
            value={info.binary}
            actions={
              <IconButton className="size-7" aria-label={t('svcForms.runtime.copyBinary')} onClick={() => copy(info.binary)} disabled={!info.binary}>
                <Icon name="copy" />
              </IconButton>
            }
          />
          {info.javaHome && (
            <Row
              label="JAVA_HOME"
              value={info.javaHome}
              actions={
                <IconButton className="size-7" aria-label="JAVA_HOME" onClick={() => copy(info.javaHome ?? '')}>
                  <Icon name="copy" />
                </IconButton>
              }
            />
          )}
        </div>
      </div>

      <div className="flex flex-col gap-2">
        <Toggle
          label={t('svcForms.runtime.onPath', { name })}
          checked={info.onPath}
          onChange={(checked) => void setOnPath(checked)}
        />
        <Hint>{t('svcForms.runtime.onPathHint', { name })}</Hint>
      </div>

      <div className="flex flex-col gap-2">
        <div className="flex items-center justify-between gap-2">
          <h3 className="text-sm font-semibold text-foreground">{t('svcForms.runtime.check')}</h3>
          <Button size="sm" variant="primary" onClick={check} disabled={probing || !info.binary}>
            <Icon name="play" />
            {probing ? t('svcForms.runtime.checking') : t('svcForms.runtime.runCheck', { cmd })}
          </Button>
        </div>
        {probe ? (
          <code
            dir="ltr"
            className={`select-all whitespace-pre-line break-all rounded-md border px-3 py-2 text-start font-mono text-xs ${
              probe.ok ? 'border-success/30 bg-success/5' : 'border-danger/30 bg-danger/5 text-danger'
            }`}
          >
            {probe.text}
          </code>
        ) : (
          <Hint>{t('svcForms.runtime.checkHint', { cmd })}</Hint>
        )}
      </div>

      {info.missing === 'xcode-clt' && (
        <Callout tone="warning" role="status">
          <Trans i18nKey="svcForms.runtime.rustNoClt" components={{ code: <code dir="ltr" /> }} />
        </Callout>
      )}

      <Hint>
        <Trans i18nKey={`svcForms.runtime.notes.${id}`} components={{ code: <code /> }} />
      </Hint>
      {id === 'rust' && envkit.platform === 'win32' && (
        <Hint>
          <Trans i18nKey="svcForms.runtime.rustWindows" components={{ code: <code /> }} />
        </Hint>
      )}
    </div>
  );
}
