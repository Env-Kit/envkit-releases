import { useEffect, useId, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Input, NewDot } from '@/components/ui/primitives';
import { useSeenFeature } from '@/lib/seen-feature';
import { useDirtyFlag } from '@/lib/dirty-guard';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';

export { isMysqlRootAccessDenied } from './mysql-root-access';

/**
 * "Root password" + Save, shown under a MySQL/MariaDB ERROR 1045. The password
 * goes to main once and is stored in config.toml; EnvKit's own clients send it
 * through MYSQL_PWD. Never echoed back, never put in a toast or an error.
 */
export function MysqlRootPasswordForm({
  onSaved,
  className = 'mt-3',
}: {
  onSaved?: () => Promise<void> | void;
  className?: string;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const id = useId();
  const { seen, markSeen } = useSeenFeature('feat-db-mysql-root-password');
  const [password, setPassword] = useState('');
  const kept = useDirtyFlag(password !== '', undefined, password);
  const [saving, setSaving] = useState(false);
  // Whether one is saved; the value itself never comes back from main.
  const [saved, setSaved] = useState(false);

  useEffect(() => {
    let live = true;
    envkit.databases
      .hasMysqlRootPassword()
      .then((has) => live && setSaved(has))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, []);

  const save = async (value: string) => {
    markSeen();
    setSaving(true);
    try {
      const res = await envkit.databases.setMysqlRootPassword(value);
      if (value === password) kept();
      setPassword((now) => (now === value ? '' : now));
      setSaved(res.saved);
      toast.success(t(res.saved ? 'databases.rootPassword.saved' : 'databases.rootPassword.cleared'));
      await onSaved?.();
    } catch {
      toast.error(t('databases.rootPassword.saveFailed'), { reported: false });
    } finally {
      setSaving(false);
    }
  };

  return (
    <form
      className={`${className} flex flex-col gap-2`}
      onSubmit={(e) => {
        e.preventDefault();
        void save(password);
      }}
    >
      <label htmlFor={id} className="flex items-center gap-2 text-sm font-medium">
        {t('databases.rootPassword.label')}
        {!seen && <NewDot title={t('nav.newFeature')} />}
      </label>
      <div className="flex gap-2">
        <Input
          id={id}
          type="password"
          autoComplete="off"
          controlSize="sm"
          value={password}
          onFocus={markSeen}
          onChange={(e) => setPassword(e.target.value)}
          placeholder={saved ? t('databases.rootPassword.savedPlaceholder') : t('databases.rootPassword.placeholder')}
        />
        <Button size="sm" variant="primary" type="submit" busy={saving} disabled={saving || (!password && !saved)}>
          {t('common.save')}
        </Button>
        {saved && (
          <Button size="sm" type="button" disabled={saving} onClick={() => void save('')}>
            {t('databases.rootPassword.clear')}
          </Button>
        )}
      </div>
      <p className="text-xs text-text-muted">{t('databases.rootPassword.help')}</p>
    </form>
  );
}
