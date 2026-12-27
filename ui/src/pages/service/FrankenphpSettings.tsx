import { useEffect, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import { Badge, Button, Empty, Hint, Toggle, StatusPill } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSavedForm } from '@/lib/saved-form';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';

/** Keep in sync with PHP_RECOMMENDED_EXTENSIONS in engine/php-extensions.ts (UI badge only). */
const RECOMMENDED = new Set([
  'curl',
  'exif',
  'fileinfo',
  'gd',
  'intl',
  'mbstring',
  'mysqli',
  'openssl',
  'pdo_mysql',
  'pdo_pgsql',
  'pdo_sqlite',
  'sqlite3',
  'zip',
]);

type ExtData = Awaited<ReturnType<typeof envkit.frankenphp.extensions>>;
type PeclData = Awaited<ReturnType<typeof envkit.frankenphp.pecl>>;

/**
 * FrankenPHP's embedded PHP extensions — Windows zip ships `ext/php_*.dll`.
 * macOS (and builds without ext/) show a one-line compiled-in hint instead.
 */
export function FrankenphpSettings() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  const [data, setData] = useState<ExtData | null>(null);
  const [pecl, setPecl] = useState<PeclData | null>(null);
  // One box per extension: one that an install below just turned on shows as on, whatever else is changed.
  const { form, dirty, set, stored } = useSavedForm(
    data && Object.fromEntries([...data.available, ...data.enabled].map((name) => [name, data.enabled.includes(name)])),
    data,
  );
  const selected = new Set(Object.keys(form).filter((name) => form[name]));
  const isWin = envkit.platform === 'win32';

  const load = async () => {
    const [next, peclNext] = await Promise.all([
      envkit.frankenphp.extensions(),
      // Windows-only, and best-effort: a binary whose build can't be read just
      // hides the section rather than failing the whole tab.
      isWin ? envkit.frankenphp.pecl().catch(() => null) : Promise.resolve(null),
    ]);
    setData(next);
    setPecl(peclNext);
  };

  useEffect(() => {
    void load();
  }, []);

  if (!data) return <Empty>{t('svcForms.frankenphp.loading')}</Empty>;

  // Loadable modules only exist where the build ships an ext/ dir (the Windows
  // zip). The macOS release is one static binary — but it still HAS extensions,
  // 77 of them, so show those instead of the bare "compiled in" line that used
  // to be the whole page there (#123).
  const hasLoadable = isWin && data.available.length > 0;
  const builtin = data.builtin ?? [];
  if (!hasLoadable && builtin.length === 0) {
    return <Hint>{t('svcForms.frankenphp.compiledInHint')}</Hint>;
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col gap-1">
        <h3 className="text-sm font-semibold text-foreground">
          {t('svcForms.frankenphp.extensionsTitle')}
        </h3>
        <Hint>
          {!hasLoadable
            ? t('svcForms.frankenphp.compiledInHint')
            : data.usingDefaults
              ? t('svcForms.frankenphp.usingDefaults')
              : t('svcForms.frankenphp.usingCustom')}
        </Hint>
      </div>

      <div className="overflow-hidden rounded-lg border border-border">
        {/* Compiled into the binary: always on, so no toggle. On macOS this is the
            whole list — the static build ships no ext/ dir (#123). */}
        {data.builtin?.map((name) => (
          <div
            key={`builtin-${name}`}
            className="flex items-center gap-3 border-b border-border/60 px-4 py-2 last:border-0"
          >
            <code className="text-sm text-foreground">{name}</code>
            <Badge tone="primary">{t('svcForms.php.builtIn')}</Badge>
            {RECOMMENDED.has(name) && (
              <Badge tone="accent">{t('svcForms.common.recommended')}</Badge>
            )}
          </div>
        ))}
        {(hasLoadable ? data.available : []).map((name) => (
          <div
            key={name}
            className="flex items-center gap-3 border-b border-border/60 px-4 py-2 last:border-0"
          >
            <Toggle
              label={<code className="text-sm text-foreground">{name}</code>}
              checked={selected.has(name)}
              onChange={(on) => set(name, on)}
            />
            {RECOMMENDED.has(name) && (
              <Badge tone="accent">{t('svcForms.common.recommended')}</Badge>
            )}
          </div>
        ))}
      </div>

      {hasLoadable && (
      <div className="flex items-center gap-2">
        <Button
          busy={isBusy('frankenphp-ext-save')}
          variant="primary"
          size="sm"
          disabled={!dirty}
          onClick={() =>
            runAction({
              key: 'frankenphp-ext-save',
              label: t('svcForms.frankenphp.saveLabel'),
              global: true,
              successToast: false,
              run: async () => {
                await envkit.frankenphp.setExtensions([...selected]);
                stored();
                await refresh();
                await load();
                toast.success(t('svcForms.frankenphp.saved'));
              },
            })
          }
        >
          {t('svcForms.frankenphp.save')}
        </Button>
        <Button
          busy={isBusy('frankenphp-ext-reset')}
          size="sm"
          disabled={data.usingDefaults && !dirty}
          onClick={() =>
            runAction({
              key: 'frankenphp-ext-reset',
              label: t('svcForms.frankenphp.resetLabel'),
              global: true,
              successToast: false,
              run: async () => {
                await envkit.frankenphp.setExtensions(null);
                stored();
                await refresh();
                await load();
                toast.success(t('svcForms.frankenphp.resetDone'));
              },
            })
          }
        >
          {t('svcForms.frankenphp.reset')}
        </Button>
      </div>
      )}

      {/* PECL for FrankenPHP's OWN embedded PHP. Its zip ships 36 modules and no
          redis, so this is the only way to get phpredis (and xdebug) in there;
          the DLL is proven to load before it reaches the generated ini. */}
      {pecl?.build && pecl.packages.length > 0 && (
        <div>
          <h4 className="mb-2 text-sm font-semibold text-foreground">
            {t('svcForms.php.installPecl')}
          </h4>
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
          <div className="overflow-hidden rounded-lg border border-border">
            {pecl.packages.map((pkg) => {
              const on = selected.has(pkg.iniName);
              return (
                <div
                  key={pkg.peclName}
                  className="flex items-center gap-3 border-b border-border/60 px-4 py-2 last:border-0"
                >
                  <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                    <span className="flex items-baseline gap-2">
                      <code className="text-sm text-foreground">{pkg.iniName}</code>
                      <span className="text-xs text-text-muted">{pkg.label}</span>
                    </span>
                    {/* What the DLL needs from the machine itself (Oracle client, ODBC driver). */}
                    {!pkg.dllPresent && pkg.requires && (
                      <span className="text-xs text-text-muted">{pkg.requires}</span>
                    )}
                  </span>
                  <StatusPill state={pkg.dllPresent ? (on ? 'ready' : 'muted') : 'notSetUp'}>
                    {pkg.dllPresent
                      ? on
                        ? t('svcForms.php.installedOn')
                        : t('svcForms.php.installedOff')
                      : t('svcForms.php.notInstalled')}
                  </StatusPill>
                  {pkg.dllPresent && on ? (
                    <span className="text-xs text-text-muted">{t('svcForms.php.ready')}</span>
                  ) : (
                    <Button
                      busy={isBusy(`frankenphp-pecl-${pkg.peclName}`)}
                      size="sm"
                      variant={pkg.dllPresent ? 'ghost' : 'primary'}
                      onClick={() =>
                        runAction({
                          key: `frankenphp-pecl-${pkg.peclName}`,
                          label: t('svcForms.php.installPkg', { name: pkg.peclName }),
                          global: true,
                          successToast: false,
                          run: async () => {
                            await envkit.frankenphp.installPecl(pkg.peclName);
                            await refresh();
                            await load();
                            toast.success(t('svcForms.frankenphp.saved'));
                          },
                        })
                      }
                    >
                      {pkg.dllPresent
                        ? t('svcForms.common.enable')
                        : t('svcForms.php.installPkg', { name: pkg.peclName })}
                    </Button>
                  )}
                </div>
              );
            })}
          </div>
        </div>
      )}

      <Hint>
        <Trans i18nKey="svcForms.frankenphp.footnote" components={{ code: <code /> }} />
      </Hint>
    </div>
  );
}
