import { useCallback, useEffect, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';
import type { PgvectorStatus } from '@shared/ipc';
import { isNewerPgvectorVersion } from '@shared/pgvector';
import { Button, Hint, NewDot, StatusPill } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSeenFeature } from '@/lib/seen-feature';
import { useConfirm } from '@/lib/use-confirm';
import { useToast } from '@/lib/toast';

/**
 * pgvector for the selected PostgreSQL version. Installing only copies the
 * extension files into this Postgres; enabling it per database with
 * `CREATE EXTENSION vector;` stays the user's choice, so the card shows that
 * statement instead of running it. On Linux (new EnvKit) the server is the
 * distribution's, so Install adds the distro's pgvector package (`status.package`)
 * through the admin prompt instead of a download.
 */
export function PgvectorCard({ version }: { version: string }) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const toast = useToast();
  const { confirm, dialog } = useConfirm();
  const [status, setStatus] = useState<PgvectorStatus | null>(null);
  // Shipped in 1.0.8: Install on Linux.
  const { seen, markSeen } = useSeenFeature('feat-pgvector-linux');

  const refresh = useCallback(async () => {
    try {
      setStatus(await envkit.postgres.pgvectorStatus(version));
    } catch {
      setStatus(null);
    }
  }, [version]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  if (!status) return null;

  const installed = status.installedVersion !== null;
  const pkg = status.package ?? null;
  // Only offer newer builds: a hand-installed newer pgvector must not be "updated" down.
  const upgradable =
    installed &&
    status.availableVersion !== null &&
    isNewerPgvectorVersion(status.availableVersion, status.installedVersion ?? '');

  const install = () =>
    runAction({
      key: `pgvector-install-${version}`,
      label: t('svcForms.postgres.pgvector.install'),
      global: true,
      successToast: false,
      run: async () => {
        markSeen();
        let next = await envkit.postgres.installPgvector(version);
        if (next.needsRepository) {
          // Linux: the distribution has no package for this major. Adding the PostgreSQL
          // project's repository changes the system's package sources, so it is asked first.
          const ok = await confirm({
            title: t('svcForms.postgres.pgvector.repoTitle'),
            message: (
              <Trans
                i18nKey="svcForms.postgres.pgvector.repoBody"
                values={{ repo: next.needsRepository, pkg: next.package ?? 'pgvector', major: next.pgMajor }}
                components={{ code: <code dir="ltr" /> }}
              />
            ),
            confirmLabel: t('svcForms.postgres.pgvector.repoConfirm'),
          });
          setStatus(next);
          if (!ok) return;
          next = await envkit.postgres.installPgvector(version, { addRepository: true });
        }
        setStatus(next);
        toast.success(t('svcForms.postgres.pgvector.installed'));
      },
    });

  return (
    <div className="mt-4 flex flex-col gap-2">
      {dialog}
      <h3 className="text-sm font-semibold text-foreground">
        {t('svcForms.postgres.pgvector.title')}
      </h3>
      <div className="flex flex-wrap items-center gap-3 rounded-md border border-border bg-surface/40 px-3 py-2 text-sm">
        <span className="font-mono" dir="ltr">
          pgvector{installed ? ` ${status.installedVersion}` : ''} · PostgreSQL {status.pgMajor}
        </span>
        {installed ? (
          <StatusPill state="ready">{t('svcForms.postgres.pgvector.stateInstalled')}</StatusPill>
        ) : (
          <StatusPill state="notSetUp">{t('svcForms.postgres.pgvector.stateMissing')}</StatusPill>
        )}
        <span className="ms-auto">
          {pkg !== null && !installed && !seen && <NewDot title={t('nav.newFeature')} />}
          {((status.availableVersion !== null && (!installed || upgradable)) || (pkg !== null && !installed)) && (
            <Button size="sm" onClick={install}>
              {upgradable
                ? t('svcForms.postgres.pgvector.update', { version: status.availableVersion })
                : t('svcForms.postgres.pgvector.install')}
            </Button>
          )}
        </span>
      </div>
      {installed ? (
        <Hint>
          <Trans i18nKey="svcForms.postgres.pgvector.enableHint" components={{ code: <code dir="ltr" /> }} />
        </Hint>
      ) : status.unavailableReason === 'no-artifact' ? (
        <Hint>
          {status.supportedMajors.length > 0
            ? t('svcForms.postgres.pgvector.unavailableMajor', {
                major: status.pgMajor,
                majors: status.supportedMajors.join(', '),
              })
            : t('svcForms.postgres.pgvector.unavailablePlatform')}
        </Hint>
      ) : status.unavailableReason === 'unknown-layout' ? (
        <Hint>{t('svcForms.postgres.pgvector.unknownLayout')}</Hint>
      ) : pkg !== null ? (
        <Hint>
          <Trans
            i18nKey="svcForms.postgres.pgvector.aboutPackage"
            values={{ pkg }}
            components={{ code: <code dir="ltr" /> }}
          />
        </Hint>
      ) : (
        <Hint>
          <Trans i18nKey="svcForms.postgres.pgvector.about" components={{ code: <code dir="ltr" /> }} />
        </Hint>
      )}
    </div>
  );
}
