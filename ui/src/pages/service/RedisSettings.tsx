import { useEffect, useState } from 'react';
import { PasswordInput } from '@/components/ui/PasswordInput';
import { Trans, useTranslation } from 'react-i18next';
import { Button, Empty, Field, Hint, Input, Toggle } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSavedForm } from '@/lib/saved-form';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';

type RedisData = Awaited<ReturnType<typeof envkit.redis.getSettings>>;

const POLICIES = [
  'noeviction',
  'allkeys-lru',
  'allkeys-lfu',
  'volatile-lru',
  'volatile-lfu',
  'allkeys-random',
  'volatile-random',
  'volatile-ttl',
];

export function RedisSettings() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  const [data, setData] = useState<RedisData | null>(null);
  const { form, set, stored } = useSavedForm(
    data && {
      port: String(data.port),
      password: data.password,
      maxmemory: data.maxmemory,
      policy: data.maxmemoryPolicy || 'noeviction',
      appendonly: data.appendonly,
    },
    data,
  );

  const load = async () => setData(await envkit.redis.getSettings());

  useEffect(() => {
    void load();
  }, []);

  if (!data) return <Empty>{t('svcForms.redis.loading')}</Empty>;

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col gap-3">
        <Field label={t('svcForms.redis.port')}>
          <Input
            className="max-w-40"
            value={form.port}
            onChange={(e) => set('port', e.target.value)}
            inputMode="numeric"
          />
        </Field>

        <Field label={t('svcForms.redis.password')}>
          <PasswordInput
            wrapperClassName="max-w-md"
            value={form.password}
            onChange={(e) => set('password', e.target.value)}
            placeholder={t('svcForms.redis.noPassword')}
            autoComplete="off"
          />
        </Field>

        <Field label={t('svcForms.redis.maxMemory')}>
          <Input
            className="max-w-40"
            value={form.maxmemory}
            onChange={(e) => set('maxmemory', e.target.value)}
            placeholder="256mb"
          />
        </Field>

        <Field label={t('svcForms.redis.evictionPolicy')}>
          <Dropdown
            className="max-w-xs"
            ariaLabel={t('svcForms.redis.evictionPolicyAria')}
            value={form.policy}
            options={POLICIES.map((p) => ({ value: p, label: p }))}
            onChange={(v) => set('policy', v)}
          />
        </Field>

        <Toggle
          label={t('svcForms.redis.appendOnly')}
          checked={form.appendonly}
          onChange={(on) => set('appendonly', on)}
        />
      </div>

      <div className="flex items-center gap-2">
        <Button
          busy={isBusy('redis-save')}
          variant="primary"
          size="sm"
          onClick={() =>
            runAction({
              key: 'redis-save',
              label: t('svcForms.redis.saveLabel'),
              global: true,
              successToast: false,
              run: async () => {
                await envkit.redis.saveSettings({
                  port: Number(form.port),
                  password: form.password,
                  maxmemory: form.maxmemory,
                  maxmemoryPolicy: form.policy === 'noeviction' ? '' : form.policy,
                  appendonly: form.appendonly,
                });
                stored();
                await refresh();
                await load();
                toast.success(t('svcForms.redis.saved'));
              },
            })
          }
        >
          {t('svcForms.redis.saveAndRestart')}
        </Button>
        <Button
          busy={isBusy('redis-open-conf')}
          size="sm"
          onClick={() =>
            runAction({
              key: 'redis-open-conf',
              label: t('svcForms.redis.openConf'),
              successToast: false,
              run: async () => {
                await envkit.redis.openConf();
                toast.success(t('svcForms.redis.confOpened'));
              },
            })
          }
        >
          {t('svcForms.redis.openConf')}
        </Button>
      </div>

      <Hint>
        <Trans i18nKey="svcForms.redis.footnote" components={{ code: <code /> }} />
      </Hint>
      {!data.aclSupported && (
        <Hint>
          <Trans
            i18nKey="svcForms.redis.aclHint"
            components={{ code: <code />, strong: <strong /> }}
          />
        </Hint>
      )}
    </div>
  );
}
