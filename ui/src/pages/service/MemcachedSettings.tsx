import { useConfirm } from '@/lib/use-confirm';
import { useCallback, useEffect, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import { Link } from 'react-router-dom';
import type { MemcachedStatsSnapshot } from '@shared/ipc';
import { Button, Empty, Field, Hint, Input, StatusPill } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { prettifyError } from '@/lib/pretty-error';
import { useSavedForm } from '@/lib/saved-form';
import { runtimeStatus, useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';

type MemcachedData = Awaited<ReturnType<typeof envkit.memcached.getSettings>>;

const STATS_POLL_MS = 5_000;

function formatBytes(n: number): string {
  if (n >= 1024 * 1024 * 1024) return `${(n / (1024 * 1024 * 1024)).toFixed(1)} GB`;
  if (n >= 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  if (n >= 1024) return `${(n / 1024).toFixed(0)} KB`;
  return `${n} B`;
}

function formatUptime(seconds: number): string {
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  if (d > 0) return `${d}d ${h}h`;
  if (h > 0) return `${h}h ${m}m`;
  return `${m}m ${seconds % 60}s`;
}

function Stat({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex flex-col gap-0.5 rounded-md border border-border bg-surface/40 px-3 py-2">
      <span className="text-xs text-text-muted">{label}</span>
      <span className="font-mono text-sm" dir="ltr">
        {value}
      </span>
    </div>
  );
}

/** Live `stats` while the page is visible; pauses when hidden (idle-CPU rule). */
function useMemcachedStats(running: boolean) {
  const [stats, setStats] = useState<MemcachedStatsSnapshot | null>(null);
  const [error, setError] = useState<string | null>(null);
  const refresh = useCallback(async () => {
    try {
      setStats(await envkit.memcached.stats());
      setError(null);
    } catch (err) {
      setStats(null);
      setError(prettifyError(err));
    }
  }, []);
  useEffect(() => {
    if (!running) {
      setStats(null);
      return;
    }
    let timer: ReturnType<typeof setInterval> | null = null;
    const start = () => {
      if (timer) return;
      void refresh();
      timer = setInterval(() => void refresh(), STATS_POLL_MS);
    };
    const stop = () => {
      if (timer) clearInterval(timer);
      timer = null;
    };
    const onVisibility = () => (document.hidden ? stop() : start());
    if (!document.hidden) start();
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      stop();
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [running, refresh]);
  return { stats, error, refresh };
}

type PhpExtState = 'loading' | 'enabled' | 'disabled' | 'missing' | 'no-php';

/** Does the ACTIVE PHP have the `memcached` extension? (The PHP page manages the rest.) */
function usePhpMemcachedExtension() {
  const [state, setState] = useState<PhpExtState>('loading');
  const [phpVersion, setPhpVersion] = useState('');
  const refresh = useCallback(async () => {
    try {
      const data = (await envkit.php.extensions()) as { version?: string; extensions: { name: string; enabled: boolean }[] } | null;
      if (!data) {
        setState('no-php');
        return;
      }
      setPhpVersion(data.version ?? '');
      const ext = data.extensions.find((e) => e.name === 'memcached');
      setState(!ext ? 'missing' : ext.enabled ? 'enabled' : 'disabled');
    } catch {
      setState('no-php');
    }
  }, []);
  useEffect(() => {
    void refresh();
  }, [refresh]);
  return { state, phpVersion, refresh };
}

/**
 * The server is only half the story: PHP talks to it through the `memcached`
 * PECL extension, which lives on the PHP page. Show its state for the active
 * PHP right here and offer the one-click fix (enable, or PECL-install on
 * Windows), so "I installed Memcached but PHP says class not found" has an
 * answer on the page the user is already looking at.
 */
function PhpExtensionCard() {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const toast = useToast();
  const { state, phpVersion, refresh } = usePhpMemcachedExtension();
  const isWin = envkit.platform === 'win32';

  const enable = () =>
    runAction({
      key: 'memcached-php-ext-enable',
      label: t('svcForms.memcached.phpExt.enable'),
      global: true,
      successToast: false,
      run: async () => {
        await envkit.php.setExtension('memcached', true);
        await envkit.php.restart();
        await refresh();
        toast.success(t('svcForms.memcached.phpExt.enabled'));
      },
    });
  const install = () =>
    runAction({
      key: 'memcached-php-ext-install',
      label: t('svcForms.memcached.phpExt.install'),
      global: true,
      successToast: false,
      run: async () => {
        await envkit.php.installPecl('memcached');
        await envkit.php.restart();
        await refresh();
        toast.success(t('svcForms.memcached.phpExt.enabled'));
      },
    });

  const badge =
    state === 'enabled' ? (
      <StatusPill state="ready">{t('svcForms.memcached.phpExt.stateEnabled')}</StatusPill>
    ) : state === 'disabled' ? (
      <StatusPill state="muted">{t('svcForms.memcached.phpExt.stateDisabled')}</StatusPill>
    ) : state === 'missing' ? (
      <StatusPill state="notSetUp">{t('svcForms.memcached.phpExt.stateMissing')}</StatusPill>
    ) : null;

  return (
    <div className="flex flex-col gap-2">
      <h3 className="text-sm font-semibold text-foreground">{t('svcForms.memcached.phpExt.title')}</h3>
      <div className="flex flex-wrap items-center gap-3 rounded-md border border-border bg-surface/40 px-3 py-2 text-sm">
        <span className="font-mono" dir="ltr">
          php_memcached{phpVersion ? ` · PHP ${phpVersion}` : ''}
        </span>
        {badge}
        <span className="ms-auto flex items-center gap-2">
          {state === 'disabled' && (
            <Button size="sm" variant="primary" onClick={enable}>
              {t('svcForms.memcached.phpExt.enable')}
            </Button>
          )}
          {state === 'missing' && isWin && (
            <Button size="sm" variant="primary" onClick={install}>
              <Icon name="download" />
              {t('svcForms.memcached.phpExt.install')}
            </Button>
          )}
          <Link to="/services/php" className="text-xs text-primary hover:underline">
            {t('svcForms.memcached.phpExt.openPhp')}
          </Link>
        </span>
      </div>
      {state === 'no-php' && <Hint>{t('svcForms.memcached.phpExt.noPhp')}</Hint>}
      {state === 'missing' && !isWin && <Hint>{t('svcForms.memcached.phpExt.macHint')}</Hint>}
    </div>
  );
}

export function MemcachedSettings() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh, status } = useStore();
  const toast = useToast();
  const [data, setData] = useState<MemcachedData | null>(null);
  const { form, set, stored } = useSavedForm(
    data && { port: String(data.port), memoryMb: String(data.memoryMb), maxConnections: String(data.maxConnections) },
    data,
  );

  const running = runtimeStatus(status, 'memcached').state === 'running';
  const { stats, error, refresh: refreshStats } = useMemcachedStats(running);

  const load = async () => setData(await envkit.memcached.getSettings());

  useEffect(() => {
    void load();
  }, []);
  const { confirm, dialog: confirmDialog } = useConfirm();
  if (!data) return <Empty>{t('svcForms.memcached.loading')}</Empty>;

  // Emptying the cache asks first, as Redis's "Flush DB" does (a plain confirm is enough for a cache).
  const flush = async () => {
    const ok = await confirm({
      title: t('svcForms.memcached.flushTitle'),
      message: t('svcForms.memcached.flushBody'),
      confirmLabel: t('svcForms.memcached.flush'),
      variant: 'danger',
    });
    if (!ok) return;
    await runAction({
      key: 'memcached-flush',
      label: t('svcForms.memcached.flush'),
      global: true,
      successToast: false,
      run: async () => {
        await envkit.memcached.flush();
        toast.success(t('svcForms.memcached.flushed'));
        await refreshStats();
      },
    });
  };

  const endpoint = `127.0.0.1:${data.port}`;

  return (
    <div className="flex flex-col gap-5">
      {confirmDialog}
      <div className="flex flex-col gap-2">
        <div className="flex items-center justify-between gap-2">
          <h3 className="text-sm font-semibold text-foreground">
            {t('svcForms.memcached.stats')}
          </h3>
          <div className="flex items-center gap-1">
            <Button size="sm" onClick={() => void refreshStats()} disabled={!running}>
              <Icon name="refresh" />
              {t('svcForms.memcached.refresh')}
            </Button>
            <Button size="sm" variant="danger" onClick={() => void flush()} disabled={!running}>
              <Icon name="clear" />
              {t('svcForms.memcached.flush')}
            </Button>
          </div>
        </div>
        {!running ? (
          <Empty>{t('svcForms.memcached.notRunning', { endpoint })}</Empty>
        ) : error ? (
          <Empty>{t('svcForms.memcached.statsError', { endpoint, error })}</Empty>
        ) : stats ? (
          <div className="grid grid-cols-2 gap-2 sm:grid-cols-3">
            <Stat label={t('svcForms.memcached.endpoint')} value={endpoint} />
            <Stat label={t('svcForms.memcached.uptime')} value={formatUptime(stats.uptimeSeconds)} />
            <Stat label={t('svcForms.memcached.items')} value={String(stats.currItems)} />
            <Stat label={t('svcForms.memcached.memory')} value={`${formatBytes(stats.bytes)} / ${formatBytes(stats.limitBytes)}`} />
            <Stat label={t('svcForms.memcached.connections')} value={String(stats.currConnections)} />
            <Stat
              label={t('svcForms.memcached.hitRatio')}
              value={stats.hitRatio === null ? '—' : `${(stats.hitRatio * 100).toFixed(1)}% (${stats.getHits}/${stats.getHits + stats.getMisses})`}
            />
            <Stat label={t('svcForms.memcached.evictions')} value={String(stats.evictions)} />
          </div>
        ) : (
          <Empty>{t('svcForms.memcached.statsLoading')}</Empty>
        )}
      </div>

      <div className="flex flex-col gap-3">
        <h3 className="text-sm font-semibold text-foreground">{t('svcForms.memcached.settings')}</h3>
        <Field label={t('svcForms.memcached.port')}>
          <Input className="max-w-40" value={form.port} onChange={(e) => set('port', e.target.value)} inputMode="numeric" />
        </Field>
        <Field label={t('svcForms.memcached.memoryMb')}>
          <Input className="max-w-40" value={form.memoryMb} onChange={(e) => set('memoryMb', e.target.value)} inputMode="numeric" />
        </Field>
        <Field label={t('svcForms.memcached.maxConnections')}>
          <Input className="max-w-40" value={form.maxConnections} onChange={(e) => set('maxConnections', e.target.value)} inputMode="numeric" />
        </Field>
        <Button
          busy={isBusy('memcached-save')}
          variant="primary"
          size="sm"
          className="w-fit"
          onClick={() =>
            runAction({
              key: 'memcached-save',
              label: t('svcForms.memcached.saveLabel'),
              global: true,
              successToast: false,
              run: async () => {
                await envkit.memcached.saveSettings({
                  port: Number(form.port) || data.port,
                  memoryMb: Number(form.memoryMb) || data.memoryMb,
                  maxConnections: Number(form.maxConnections) || data.maxConnections,
                });
                stored();
                await refresh();
                await load();
                toast.success(t('svcForms.memcached.saved'));
              },
            })
          }
        >
          {t('svcForms.memcached.saveAndRestart')}
        </Button>
      </div>
      <PhpExtensionCard />
      <Hint>
        <Trans i18nKey="svcForms.memcached.footnote" components={{ code: <code /> }} />
      </Hint>
    </div>
  );
}
