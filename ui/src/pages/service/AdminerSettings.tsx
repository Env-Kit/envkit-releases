import { useState, type ReactNode } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import { Button, Hint, IconButton } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';
import { adminerUrl, type AdminerEngine } from '../../../../shared/adminer-links';
import { httpsAuthority } from '@shared/site-url';
import { configHttpsPort } from '@/lib/site-url';
import { useStore } from '@/lib/store';
import { copyText } from '@/lib/clipboard';

/** The fixed password EnvKit's generated adminer-plugins.php verifies (see bundled/adminer-configure.ts). */
export const ADMINER_FORM_PASSWORD = 'envkit';

function CredRow({
  label,
  value,
  secret,
  revealed,
  onCopy,
  copyAria,
  extra,
}: {
  label: string;
  value: string;
  secret?: boolean;
  revealed?: boolean;
  onCopy: () => void;
  copyAria: string;
  extra?: ReactNode;
}) {
  const shown = secret && !revealed ? '••••••••' : value;
  return (
    <div className="flex items-center justify-between gap-3 py-1.5">
      <span className="shrink-0 text-xs text-text-muted">{label}</span>
      <div className="flex min-w-0 items-center gap-1">
        <span className="truncate font-mono text-sm" dir="ltr">
          {shown}
        </span>
        {extra}
        <IconButton className="size-7" aria-label={copyAria} onClick={onCopy}>
          <Icon name="copy" />
        </IconButton>
      </div>
    </div>
  );
}

export function AdminerSettings({
  hostname,
  mysqlPort,
  pgPort,
}: {
  hostname: string;
  mysqlPort: number;
  pgPort: number;
}) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const toast = useToast();
  const [showPassword, setShowPassword] = useState(false);

  const authority = httpsAuthority(hostname, configHttpsPort(useStore().config));
  const url = `https://${authority}`;

  const copy = (value: string) =>
    runAction({
      key: 'adminer-copy',
      successToast: false,
      run: async () => {
        if (await copyText(value)) {
          toast.success(t('svcForms.adminer.copied'));
        } else {
          toast.error(t('dbEnv.copyFailed'), { reported: false });
        }
      },
    });

  const open = (target: string, key: string) =>
    runAction({
      key,
      successToast: false,
      run: () => envkit.shell.openExternal(target),
    });

  const engines: Array<{ engine: AdminerEngine; label: string; port: number; user: string }> = [
    { engine: 'mysql', label: t('svcForms.adminer.mysql'), port: mysqlPort, user: 'root' },
    { engine: 'postgres', label: t('svcForms.adminer.postgres'), port: pgPort, user: 'postgres' },
  ];

  const copyAria = (label: string) => t('svcForms.adminer.copyValue', { label });

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-col gap-2">
        <div className="flex items-center justify-between gap-2">
          <h3 className="text-sm font-semibold text-foreground">
            {t('svcForms.adminer.console')}
          </h3>
          <Button size="sm" variant="primary" onClick={() => open(url, 'open-adminer')}>
            <Icon name="external" />
            {t('svcForms.adminer.open')}
          </Button>
        </div>
        <div className="rounded-md border border-border bg-surface/40 px-3 py-1">
          <CredRow label={t('svcForms.adminer.url')} value={url} onCopy={() => copy(url)} copyAria={copyAria(t('svcForms.adminer.url'))} />
          <CredRow
            label={t('svcForms.adminer.password')}
            value={ADMINER_FORM_PASSWORD}
            secret
            revealed={showPassword}
            onCopy={() => copy(ADMINER_FORM_PASSWORD)}
            copyAria={copyAria(t('svcForms.adminer.password'))}
            extra={
              <Button size="sm" onClick={() => setShowPassword((v) => !v)}>
                {showPassword ? t('svcForms.common.hide') : t('svcForms.common.show')}
              </Button>
            }
          />
        </div>
      </div>

      {engines.map(({ engine, label, port, user }) => {
        const server = `127.0.0.1:${port}`;
        const deepLink = adminerUrl(authority, engine, port);
        return (
          <div key={engine} className="flex flex-col gap-2">
            <div className="flex items-center justify-between gap-2">
              <h3 className="text-sm font-semibold text-foreground">{label}</h3>
              <Button size="sm" onClick={() => open(deepLink, `open-adminer-${engine}`)}>
                <Icon name="external" />
                {t('svcForms.adminer.openIn', { engine: label })}
              </Button>
            </div>
            <div className="rounded-md border border-border bg-surface/40 px-3 py-1">
              <CredRow label={t('svcForms.adminer.server')} value={server} onCopy={() => copy(server)} copyAria={copyAria(t('svcForms.adminer.server'))} />
              <CredRow label={t('svcForms.adminer.user')} value={user} onCopy={() => copy(user)} copyAria={copyAria(t('svcForms.adminer.user'))} />
            </div>
          </div>
        );
      })}

      <Hint>
        <Trans i18nKey="svcForms.adminer.footnote" components={{ code: <code /> }} />
      </Hint>
    </div>
  );
}
