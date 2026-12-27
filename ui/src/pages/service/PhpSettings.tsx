import { memo, useCallback, useEffect, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import { Badge, Button, Empty, Hint, Input, NewDot, SearchInput, StatusPill } from '@/components/ui/primitives';
import { Tabs, tabPanelProps } from '@/components/ui/Tabs';
import { QuickSettingsForm } from '@/pages/service/QuickSettingsForm';
import { PHP_QUICK_FIELDS } from '@/lib/constants';
import { useConfirm } from '@/lib/use-confirm';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSavedForm } from '@/lib/saved-form';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { useSeenAfterVisit, useSeenFeature } from '@/lib/seen-feature';
import type { PeclInfo, PeclPackage, PhpExtension, VersionInfo } from '@/lib/types';
import type { PhpCgiWorkersInfo } from '@shared/ipc';

// SQL Server drivers joined the PECL list in 0.33.0-beta.59 — drop the dot (and this set)
const NEW_PECL_PACKAGES = new Set(['sqlsrv', 'pdo_sqlsrv']);
const SQLSRV_FEATURE_ID = 'feat-php-pecl-sqlsrv';

const SOURCEGUARDIAN_LICENCE_URL = 'https://www.sourceguardian.com/loaders.html';

/** Why no loader can be installed for this PHP build, as a sentence (null when one can). */
function unavailableNote(pkg: PeclPackage, t: (key: string, opts?: Record<string, unknown>) => string): string | null {
  const u = pkg.unavailable;
  if (!u) return null;
  switch (u.reason) {
    case 'version':
      return pkg.peclName === 'ioncube'
        ? t('svcForms.php.ioncubeUnavailableVersion', { version: u.version, supported: u.supported })
        : t('svcForms.php.sgUnavailableVersion', { version: u.version, supported: u.supported });
    case 'noBuild':
      return t('svcForms.php.peclNoBuild', { name: pkg.iniName, version: u.version });
    case 'legacyBuild':
      return t('svcForms.php.sgUnavailableLegacy');
    case 'external':
      return t('svcForms.php.sgUnavailableExternal');
    default:
      return t('svcForms.php.sgUnavailableOs');
  }
}

interface PhpData {
  settings: Record<string, string>;
  iniPath: string;
}

/**
 * Restart THIS PHP version. The default is the shared php-fpm service; any other
 * version is its own isolated pool. (This used to make the selected version the
 * default first, so restarting PHP 8.2's settings silently switched every site
 * using the default to 8.2.)
 */
async function restartPhpVersion(version: string, t: (key: string, opts?: Record<string, unknown>) => string) {
  const info = (await envkit.services.versionInfo('php', version)) as VersionInfo;
  if (!info.installed) throw new Error(t('svcForms.php.versionNotInstalled', { version }));
  if (info.active) {
    await envkit.php.restart();
    return;
  }
  await envkit.php.stopVersion(version);
  await envkit.php.startVersion(version);
}

// memo: the parent re-renders on every 4 s status tick; the ~100-row list only
// depends on these two primitives and its own fetched state.
const PhpExtensions = memo(function PhpExtensions({ version, reloadKey }: { version: string; reloadKey: number }) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { confirm, dialog: confirmDialog } = useConfirm();
  // macOS/Linux PHP is a static build: the core set is compiled in (`builtin`,
  // shown read-only) and only the ext/*.so add-ons toggle. PECL installs stay
  // Windows-only (prebuilt DLLs); the mac add-ons ship inside the PHP build.
  const isWin = envkit.platform === 'win32';
  const [exts, setExts] = useState<PhpExtension[] | null>(null);
  // macOS install from before the ext/ add-ons existed — offer the in-place update.
  const [legacyBuild, setLegacyBuild] = useState(false);
  // Linked-in Homebrew/system PHP: not ours to rebuild — point at brew/pecl instead.
  const [externalPath, setExternalPath] = useState<string | null>(null);
  const [pecl, setPecl] = useState<PeclInfo | null>(null);
  // Seen after the first visit that showed a SQL Server row, or at once on Install.
  const sqlsrvNew = useSeenAfterVisit(
    SQLSRV_FEATURE_ID,
    Boolean(pecl?.packages?.some((p) => NEW_PECL_PACKAGES.has(p.peclName))),
  );
  const [loading, setLoading] = useState(true);
  const [query, setQuery] = useState('');

  const reload = useCallback(async () => {
    setLoading(true);
    const [data, peclData] = await Promise.all([
      envkit.php.extensions(version) as Promise<{ extensions: PhpExtension[]; legacyBuild?: boolean; externalPath?: string | null } | null>,
      envkit.php.peclInstallable(version) as Promise<PeclInfo | null>,
    ]);
    setExts(data?.extensions ?? null);
    setLegacyBuild(Boolean(data?.legacyBuild));
    setExternalPath(data?.externalPath ?? null);
    setPecl(peclData ?? null);
    setLoading(false);
  }, [version]);

  useEffect(() => {
    void reload();
  }, [reload, reloadKey]);

  const restartPrompt = async () => {
    const ok = await confirm({
      title: t('confirm2.phpRestartTitle'),
      message: t('svcForms.php.restartConfirm'),
      confirmLabel: t('svcForms.php.restart'),
      variant: 'primary',
    });
    if (ok) await restartPhpVersion(version, t);
  };

  // The restart prompt stays mounted on these branches too: a PECL install's
  // reload can land here while its runAction awaits the answer.
  if (loading && !exts) return <>{confirmDialog}<Empty>{t('svcForms.php.loadingExts')}</Empty></>;
  if (!exts) return <>{confirmDialog}<Empty>{t('svcForms.php.iniNotFound')}</Empty></>;

  const q = query.trim().toLowerCase();
  const matches = (...fields: (string | undefined)[]) =>
    !q || fields.some((f) => f?.toLowerCase().includes(q));
  const filteredExts = exts.filter((e) => matches(e.name));
  const filteredPecl = (pecl?.packages ?? []).filter((p) =>
    matches(p.peclName, p.iniName, p.label),
  );

  return (
    <div className="flex flex-col gap-5">
      <SearchInput
        controlSize="default"
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder={t('svcForms.php.searchPlaceholder')}
        aria-label={t('svcForms.php.searchPlaceholder')}
      />
      {!isWin && legacyBuild && (
        <div className="flex items-center gap-3 rounded-lg border border-border bg-surface/40 px-4 py-3">
          <p className="min-w-0 flex-1 text-sm text-text-secondary">{t('svcForms.php.legacyBuildHint')}</p>
          <Button
            busy={isBusy(`php-refresh-build-${version}`)}
            size="sm"
            variant="primary"
            className="shrink-0"
            onClick={() =>
              runAction({
                key: `php-refresh-build-${version}`,
                label: t('svcForms.php.getAddonsLabel', { version }),
                run: async () => {
                  await envkit.php.refreshBuild(version);
                  await reload();
                },
              })
            }
          >
            {t('svcForms.php.getAddons')}
          </Button>
        </div>
      )}
      {!isWin && externalPath ? (
        <Hint>
          <Trans
            i18nKey="svcForms.php.externalPhpHint"
            values={{ path: externalPath, version: version.split('.').slice(0, 2).join('.') }}
            components={{ code: <code /> }}
          />
        </Hint>
      ) : (
        !isWin && <Hint>{t('svcForms.php.compiledInHint')}</Hint>
      )}
      <div>
        <h4 className="mb-2 text-sm font-semibold text-foreground">{t('svcForms.php.bundledExts')}</h4>
        <div className="overflow-hidden rounded-lg border border-border">
          {exts.length === 0 ? (
            <Empty className="rounded-none border-0 py-6">{t('svcForms.php.noDlls')}</Empty>
          ) : filteredExts.length === 0 ? (
            <Empty className="rounded-none border-0 py-6">{t('svcForms.php.noBundledMatch', { query })}</Empty>
          ) : (
            filteredExts.map((ext) => (
              <div
                key={ext.name}
                className="flex items-center gap-3 border-b border-border/60 px-4 py-2 last:border-0"
              >
                <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <code className="text-sm text-foreground">{ext.name}</code>
                  {ext.name === 'xdebug' && <span className="text-xs text-text-muted">{t('svcForms.php.xdebugHint')}</span>}
                </span>
                {ext.recommended && <Badge tone="accent">{t('svcForms.common.recommended')}</Badge>}
                {ext.builtin ? (
                  <Badge tone="primary">{t('svcForms.php.builtIn')}</Badge>
                ) : (
                  <StatusPill state={ext.enabled ? 'ready' : 'muted'}>
                    {ext.enabled ? t('svcForms.common.enabled') : t('svcForms.common.disabled')}
                  </StatusPill>
                )}
                {!ext.builtin && (
                  <Button
                    busy={isBusy(`php-ext-${version}-${ext.name}`)}
                    size="sm"
                    onClick={() =>
                      runAction({
                        key: `php-ext-${version}-${ext.name}`,
                        label: t(ext.enabled ? 'svcForms.php.disableExt' : 'svcForms.php.enableExt', { name: ext.name }),
                        run: async () => {
                          await envkit.php.setExtension(ext.name, !ext.enabled, version);
                          await reload();
                        },
                      })
                    }
                  >
                    {t(ext.enabled ? 'svcForms.common.disable' : 'svcForms.common.enable')}
                  </Button>
                )}
              </div>
            ))
          )}
        </div>
      </div>

      {(isWin || (pecl?.packages.length ?? 0) > 0) && (
      <div>
        <h4 className="mb-2 text-sm font-semibold text-foreground">
          {isWin ? t('svcForms.php.installPecl') : t('svcForms.php.loadersTitle')}
        </h4>
        {pecl?.build && (
          <Hint className="mb-2">
            <Trans
              i18nKey="svcForms.php.peclMatch"
              values={{
                version: pecl.build.version,
                variantKey: pecl.build.variantKey,
                api: pecl.build.zendModuleApi ? `, API ${pecl.build.zendModuleApi}` : '',
              }}
              components={{ code: <code /> }}
            />
          </Hint>
        )}
        <div className="overflow-hidden rounded-lg border border-border">
          {filteredPecl.length === 0 ? (
            <Empty className="rounded-none border-0 py-6">{t('svcForms.php.noPeclMatch', { query })}</Empty>
          ) : null}
          {filteredPecl.map((pkg) => {
            const status = pkg.dllPresent
              ? pkg.enabled
                ? { state: 'ready' as const, label: t('svcForms.php.installedOn') }
                : { state: 'muted' as const, label: t('svcForms.php.installedOff') }
              : { state: 'notSetUp' as const, label: t('svcForms.php.notInstalled') };
            // A loader with no build for this PHP/OS can't be installed — say why
            // instead of offering an Install that is bound to fail.
            const note = pkg.dllPresent ? null : unavailableNote(pkg, t);
            const showLicence = pkg.peclName === 'sourceguardian' && !pkg.dllPresent && !note;
            // What the DLL needs from the machine itself (Oracle client, ODBC driver):
            // said before Install, so a load failure isn't the first mention.
            const requires = !pkg.dllPresent && !note ? pkg.requires : undefined;
            const isNew = NEW_PECL_PACKAGES.has(pkg.peclName) && !sqlsrvNew.seen;
            return (
              <div
                key={pkg.peclName}
                className="flex items-center gap-3 border-b border-border/60 px-4 py-2 last:border-0"
              >
                <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <span className="flex items-baseline gap-2">
                    <code className="text-sm text-foreground">{pkg.iniName}</code>
                    <span className="text-xs text-text-muted">{pkg.label}</span>
                    {isNew && <NewDot title={t('nav.newFeature')} />}
                  </span>
                  {note && <span className="text-xs text-text-secondary">{note}</span>}
                  {pkg.iniName === 'xdebug' && <span className="text-xs text-text-muted">{t('svcForms.php.xdebugHint')}</span>}
                  {requires && <span className="text-xs text-text-muted">{requires}</span>}
                  {showLicence && (
                    <span className="text-xs text-text-muted">
                      <Trans
                        i18nKey="svcForms.php.sgLicense"
                        components={{
                          link: (
                            <a
                              href={SOURCEGUARDIAN_LICENCE_URL}
                              className="underline underline-offset-2 hover:text-foreground"
                              onClick={(e) => {
                                e.preventDefault();
                                void envkit.shell.openExternal(SOURCEGUARDIAN_LICENCE_URL);
                              }}
                            />
                          ),
                        }}
                      />
                    </span>
                  )}
                </span>
                <StatusPill state={status.state}>{status.label}</StatusPill>
                {note ? null : pkg.dllPresent && pkg.enabled ? (
                  <span className="text-xs text-text-muted">{t('svcForms.php.ready')}</span>
                ) : pkg.dllPresent && !pkg.enabled ? (
                  <Button
                    busy={isBusy(`php-ext-${version}-${pkg.iniName}-true`)}
                    size="sm"
                    onClick={() =>
                      runAction({
                        key: `php-ext-${version}-${pkg.iniName}-true`,
                        label: t('svcForms.php.enableExt', { name: pkg.iniName }),
                        run: async () => {
                          await envkit.php.setExtension(pkg.iniName, true, version);
                          await reload();
                        },
                      })
                    }
                  >
                    {t('svcForms.common.enable')}
                  </Button>
                ) : (
                  <Button
                    busy={isBusy(`php-pecl-${version}-${pkg.peclName}`)}
                    size="sm"
                    variant="primary"
                    onClick={() =>
                      runAction({
                        key: `php-pecl-${version}-${pkg.peclName}`,
                        label: t('svcForms.php.installPkg', { name: pkg.peclName }),
                        global: true,
                        run: async () => {
                          if (NEW_PECL_PACKAGES.has(pkg.peclName)) sqlsrvNew.markSeen();
                          await envkit.php.installPecl(pkg.peclName, version);
                          await reload();
                          await restartPrompt();
                        },
                      })
                    }
                  >
                    {t('svcForms.common.install')}
                  </Button>
                )}
              </div>
            );
          })}
        </div>
        <Hint className="mt-2">
          <Trans i18nKey="svcForms.php.afterInstallHint" components={{ strong: <strong /> }} />
        </Hint>
      </div>
      )}
      {confirmDialog}
    </div>
  );
});

/**
 * Windows php-cgi workers for this version (#187): every site on the version
 * shares one pool, so this is how many of their requests run at once. Saving
 * restarts only this version's pool (the engine does that). Empty = default.
 */
function PhpCgiWorkers({ version }: { version: string }) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  // New in the release after 0.33.0-beta.68: drop the dot two releases later.
  const { seen, markSeen } = useSeenFeature('feat-php-cgi-workers');
  const [info, setInfo] = useState<PhpCgiWorkersInfo | null>(null);
  const { form, set, stored } = useSavedForm(info && { workers: info.custom ? String(info.workers) : '' }, info);

  useEffect(() => {
    let live = true;
    setInfo(null);
    envkit.php
      .cgiWorkers(version || undefined)
      .then((data) => {
        if (!live) return;
        setInfo(data);
      })
      .catch(() => {
        if (live) setInfo(null);
      });
    return () => {
      live = false;
    };
  }, [version]);

  if (!info || !info.applies) return null;

  const trimmed = form.workers.trim();
  const parsed = trimmed === '' ? null : Number(trimmed);
  const valid = parsed === null || (Number.isInteger(parsed) && parsed >= info.min && parsed <= info.max);
  const unchanged = parsed === null ? !info.custom : info.custom && parsed === info.workers;

  return (
    <div className="flex flex-col gap-2 rounded-lg border border-border bg-surface/40 px-4 py-3">
      <div className="flex items-center gap-2">
        <h3 className="text-sm font-semibold text-foreground">{t('svcForms.php.cgiWorkersTitle')}</h3>
        {!seen && <NewDot title={t('nav.newFeature')} />}
      </div>
      <Hint>{t('svcForms.php.cgiWorkersHint', { default: info.default })}</Hint>
      <div className="flex items-center gap-2">
        <Input
          type="number"
          inputMode="numeric"
          min={info.min}
          max={info.max}
          step={1}
          controlSize="sm"
          className="w-24"
          value={form.workers}
          placeholder={String(info.default)}
          aria-label={t('svcForms.php.cgiWorkersInputLabel', { version: info.version })}
          aria-invalid={!valid}
          onFocus={markSeen}
          onChange={(e) => set('workers', e.target.value)}
        />
        <Button
          busy={isBusy(`php-cgi-workers-${info.version}`)}
          size="sm"
          variant="primary"
          disabled={!valid || unchanged}
          onClick={() =>
            runAction({
              key: `php-cgi-workers-${info.version}`,
              label: t('svcForms.php.cgiWorkersSaveLabel'),
              run: async () => {
                markSeen();
                const next = await envkit.php.setCgiWorkers(info.version, parsed);
                stored();
                setInfo(next);
                await refresh();
              },
            })
          }
        >
          {t('svcForms.php.cgiWorkersSave')}
        </Button>
      </div>
      <Hint className="text-xs">{t('svcForms.php.cgiWorkersRestartNote')}</Hint>
      <Hint className="text-xs">
        {info.sites.length > 0
          ? t('svcForms.php.cgiWorkersSites', { sites: info.sites.join(', ') })
          : t('svcForms.php.cgiWorkersNoSites')}
      </Hint>
    </div>
  );
}

export function PhpSettings({ version }: { version: string }) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  const [tab, setTab] = useState<'ini' | 'extensions'>('ini');
  const [extReload, setExtReload] = useState(0);

  // Static macOS/Linux PHP has its recommended set already compiled in.
  const isWin = envkit.platform === 'win32';
  const toolbar = (
    <div className="flex items-center gap-2">
      {isWin && (
      <Button
        busy={isBusy(`php-ext-recommended-${version}`)}
        size="sm"
        onClick={() =>
          runAction({
            key: `php-ext-recommended-${version}`,
            label: t('svcForms.php.enableRecommendedLabel'),
            run: async () => {
              await envkit.php.enableRecommended(version);
              setTab('extensions');
              setExtReload((k) => k + 1);
            },
          })
        }
      >
        {t('svcForms.php.enableRecommended')}
      </Button>
      )}
      <Button
        busy={isBusy('open-php-ini')}
        size="sm"
        onClick={() =>
          runAction({
            key: 'open-php-ini',
            label: t('svcForms.php.openIni'),
            successToast: false,
            run: async () => {
              await envkit.php.openIni(version || undefined);
              toast.success(t('svcForms.php.iniOpened'));
            },
          })
        }
      >
        {t('svcForms.php.openIni')}
      </Button>
      <Button
        busy={isBusy(`php-restart-${version}`)}
        size="sm"
        onClick={() =>
          runAction({
            key: `php-restart-${version}`,
            label: t('svcForms.php.restart'),
            run: async () => {
              await restartPhpVersion(version, t);
              await refresh();
            },
          })
        }
      >
        {t('svcForms.php.restart')}
      </Button>
    </div>
  );

  return (
    <div className="flex flex-col gap-4">
      {toolbar}
      {isWin && <PhpCgiWorkers key={version} version={version} />}
      <Tabs
        idPrefix="php-settings"
        active={tab}
        onSelect={setTab}
        tabs={[
          { id: 'ini', label: t('svcForms.php.tabIni') },
          { id: 'extensions', label: t('svcForms.php.tabExtensions') },
        ]}
      />

      {/* Stays on the page under the other tab, so what is typed in it stays too. */}
      <div {...tabPanelProps('php-settings', 'ini')} hidden={tab !== 'ini'}>
        <QuickSettingsForm
          version={version}
          fields={PHP_QUICK_FIELDS}
          actionKey="php-save-settings"
          saveLabel={t('svcForms.php.saveLabel')}
          emptyText={t('svcForms.php.iniNotFound')}
          footnote={<Hint>{t('svcForms.php.footnote')}</Hint>}
          load={async (v) => {
            const data = (await envkit.php.getSettings(v)) as PhpData | null;
            if (!data) return null;
            // Normalize display_errors (php.ini may hold 1/0/on/off/stderr) to the
            // dropdown's On/Off so the current value shows correctly.
            const de = String(data.settings.display_errors ?? '').trim().toLowerCase();
            const on = ['1', 'on', 'true', 'yes', 'stderr', 'stdout'].includes(de);
            return { ...data.settings, display_errors: on ? 'On' : 'Off' };
          }}
          save={async (patch, v) => {
            await envkit.php.saveSettings(patch as Record<string, string>, v);
          }}
        />
      </div>
      {tab === 'extensions' && (
        <div {...tabPanelProps('php-settings', 'extensions')}>
          <PhpExtensions version={version} reloadKey={extReload} />
        </div>
      )}
    </div>
  );
}
