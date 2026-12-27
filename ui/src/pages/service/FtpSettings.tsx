import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useSearchParams } from 'react-router-dom';
import type { FtpInfo, FtpUser } from '@shared/ipc';
import { Button, Empty, Field, Hint, Input, NewDot, Toggle } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { useDirtyFlag } from '@/lib/dirty-guard';
import { envkit } from '@/lib/envkit';
import { useSavedForm } from '@/lib/saved-form';
import { useSeenFeature } from '@/lib/seen-feature';
import { useStore } from '@/lib/store';
import { useConfirm } from '@/lib/use-confirm';
import { useToast } from '@/lib/toast';

/** Same id as the Services card's dot (Services.tsx NEW_SERVICE_FEATURES). */
export const FTP_FEATURE_ID = 'feat-service-ftp';

const SUBHEADING = 'text-sm font-semibold text-foreground';

/**
 * The two LAN hints. FTP stays on 127.0.0.1 even with LAN access on; other devices reach it only
 * when its own "Allow connections from other devices" (`allowLan`, the form's current value) and
 * LAN access are both on. `lanOpen` is what the running engine reports.
 */
export function ftpLanHints(info: Pick<FtpInfo, 'lanAccess' | 'lanOpen'>, allowLan: boolean) {
  return {
    connect: info.lanOpen ? 'svcForms.ftp.connectLan' : 'svcForms.ftp.connectLocal',
    toggle: allowLan && !info.lanAccess ? 'svcForms.ftp.allowLanNeedsLan' : 'svcForms.ftp.allowLanHint',
  } as const;
}

/**
 * Services → FTP → Settings (envkit-releases#71): where to connect, the server's settings
 * (port, passive range, folder, FTPS, Start all) and its users. The server runs inside the
 * engine; start and stop are the page header's buttons like any service.
 */
export function FtpSettings() {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  const { confirm, dialog: confirmDialog } = useConfirm();
  const { seen, markSeen } = useSeenFeature(FTP_FEATURE_ID);
  const ftp = envkit.ftp;

  const [info, setInfo] = useState<FtpInfo | null>(null);
  const settings = info?.settings ?? null;
  const { form, set, stored } = useSavedForm(
    settings && {
      port: String(settings.port),
      passiveStart: String(settings.passiveStart),
      passiveEnd: String(settings.passiveEnd),
      root: settings.root,
      ftps: settings.ftps,
      enabled: settings.enabled,
      allowLan: settings.allowLan,
    },
    settings,
  );
  const [newName, setNewName] = useState('');
  const [newPassword, setNewPassword] = useState('');
  const [newHome, setNewHome] = useState('');
  const [editing, setEditing] = useState<string | null>(null);
  const [editPassword, setEditPassword] = useState('');
  const userAdded = useDirtyFlag(
    Boolean(newName.trim() || newPassword || newHome.trim()),
    undefined,
    JSON.stringify([newName, newPassword, newHome]),
  );
  const passwordKept = useDirtyFlag(editing !== null && editPassword !== '', undefined, editPassword);
  // Start on FTP with no user lands here (?focus=users, lib/guided-errors.ts): the add-user
  // form gets the focus and a line says why the server didn't start.
  const [params, setParams] = useSearchParams();
  const [cameToAddUser, setCameToAddUser] = useState(false);

  const load = async () => {
    if (ftp) setInfo(await ftp.getSettings());
  };
  useEffect(() => {
    void load();
    // Opening the page is the first look: the Services card's dot goes.
    return () => markSeen();
  }, []);

  useEffect(() => {
    if (!info || params.get('focus') !== 'users') return;
    setCameToAddUser(true);
    document.getElementById('ftp-users')?.scrollIntoView({ block: 'start' });
    document.getElementById('ftp-new-user')?.focus({ preventScroll: true });
    const next = new URLSearchParams(params);
    next.delete('focus');
    setParams(next, { replace: true });
  }, [info, params, setParams]);

  if (!ftp) return <Empty>{t('svcForms.ftp.notInThisApp')}</Empty>;
  if (!info) return <Empty>{t('svcForms.ftp.loading')}</Empty>;

  const setUsers = (users: FtpUser[]) => setInfo((cur) => (cur ? { ...cur, users } : cur));
  const usePort = info.status.port ?? info.settings.port;
  const lanHints = ftpLanHints(info, form.allowLan);

  const save = () =>
    runAction({
      key: 'ftp-save',
      label: t('svcForms.ftp.saveLabel'),
      global: true,
      successToast: false,
      run: async () => {
        const next = await ftp.saveSettings({
          port: Number(form.port),
          passiveStart: Number(form.passiveStart),
          passiveEnd: Number(form.passiveEnd),
          root: form.root.trim(),
          ftps: form.ftps,
          enabled: form.enabled,
          allowLan: form.allowLan,
        });
        stored();
        setInfo(next);
        await refresh();
        toast.success(t('svcForms.ftp.saved'));
      },
    });

  const addUser = () =>
    runAction({
      key: 'ftp-add-user',
      label: t('svcForms.ftp.addUserLabel'),
      global: true,
      successToast: false,
      run: async () => {
        const name = newName.trim();
        setUsers(await ftp.addUser(name, newPassword, newHome.trim()));
        userAdded();
        // Only the text that was sent goes: the next user may be half typed by now.
        setNewName((now) => (now === newName ? '' : now));
        setNewPassword((now) => (now === newPassword ? '' : now));
        setNewHome((now) => (now === newHome ? '' : now));
        toast.success(t('svcForms.ftp.userAdded', { name }));
      },
    });

  const changePassword = (name: string) =>
    runAction({
      key: `ftp-password-${name}`,
      label: t('svcForms.ftp.changePassword'),
      global: true,
      successToast: false,
      run: async () => {
        setUsers(await ftp.setPassword(name, editPassword));
        passwordKept();
        setEditing(null);
        setEditPassword('');
        toast.success(t('svcForms.ftp.passwordChanged'));
      },
    });

  const removeUser = async (name: string) => {
    const ok = await confirm({
      title: t('svcForms.ftp.removeTitle', { name }),
      message: t('svcForms.ftp.removeBody'),
      confirmLabel: t('svcForms.ftp.remove'),
      variant: 'danger',
    });
    if (!ok) return;
    await runAction({
      key: `ftp-remove-${name}`,
      label: t('svcForms.ftp.remove'),
      global: true,
      successToast: false,
      run: async () => {
        setUsers(await ftp.removeUser(name));
        toast.success(t('svcForms.ftp.removed', { name }));
      },
    });
  };

  return (
    <div className="flex flex-col gap-6">
      {confirmDialog}

      <section className="flex flex-col gap-2" aria-labelledby="ftp-connect">
        <h3 id="ftp-connect" className={`${SUBHEADING} flex items-center gap-2`}>
          {t('svcForms.ftp.connectTitle')}
          {!seen && <NewDot title={t('nav.newFeature')} />}
        </h3>
        <p className="text-sm text-text-secondary">{t('svcForms.ftp.connectHint')}</p>
        <ul className="flex flex-wrap gap-2">
          {info.hosts.map((h) => (
            <li key={h}>
              <code className="rounded-md bg-surface-raised px-2 py-1 font-mono text-xs" dir="ltr">
                {`ftp://${h}:${usePort}`}
              </code>
            </li>
          ))}
        </ul>
        <Hint className="text-xs">{t(lanHints.connect)}</Hint>
        {info.settings.ftps && <Hint className="text-xs">{t('svcForms.ftp.ftpsHint')}</Hint>}
      </section>

      <section className="flex flex-col gap-3 border-t border-border/60 pt-5" aria-labelledby="ftp-users">
        <h3 id="ftp-users" className={SUBHEADING}>
          {t('svcForms.ftp.users')}
        </h3>
        {info.usersError && (
          <p role="alert" className="text-sm text-danger" dir="ltr">
            {info.usersError}
          </p>
        )}
        {cameToAddUser && info.users.length === 0 && (
          <p role="status" className="text-sm text-text-secondary">
            {t('svcForms.ftp.needsUserToStart')}
          </p>
        )}
        {info.users.length === 0 ? (
          <Empty>{t('svcForms.ftp.noUsers')}</Empty>
        ) : (
          <ul className="flex flex-col divide-y divide-border/60 rounded-lg ring-1 ring-inset ring-border">
            {info.users.map((u) => (
              <li key={u.name} className="flex flex-col gap-2 px-3 py-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex min-w-0 flex-col">
                    <span className="font-mono text-sm text-foreground" dir="ltr">
                      {u.name}
                    </span>
                    <span className="truncate text-xs text-text-muted" dir="ltr">
                      {u.home ? `/${u.home}` : t('svcForms.ftp.wholeFolder')}
                    </span>
                  </div>
                  <div className="flex items-center gap-1">
                    <Button
                      size="sm"
                      onClick={() => {
                        setEditing(editing === u.name ? null : u.name);
                        setEditPassword('');
                      }}
                    >
                      <Icon name="lock" size={14} />
                      {t('svcForms.ftp.changePassword')}
                    </Button>
                    <Button size="sm" variant="danger" busy={isBusy(`ftp-remove-${u.name}`)} onClick={() => void removeUser(u.name)}>
                      {!isBusy(`ftp-remove-${u.name}`) && <Icon name="trash" size={14} />}
                      {t('svcForms.ftp.remove')}
                    </Button>
                  </div>
                </div>
                {editing === u.name && (
                  <form
                    className="flex flex-wrap items-end gap-2"
                    onSubmit={(e) => {
                      e.preventDefault();
                      void changePassword(u.name);
                    }}
                  >
                    <Field label={t('svcForms.ftp.newPassword', { name: u.name })}>
                      <Input
                        className="max-w-64"
                        type="password"
                        autoComplete="new-password"
                        value={editPassword}
                        onChange={(e) => setEditPassword(e.target.value)}
                      />
                    </Field>
                    <Button type="submit" size="sm" variant="primary" busy={isBusy(`ftp-password-${u.name}`)} disabled={!editPassword}>
                      {t('svcForms.ftp.savePassword')}
                    </Button>
                  </form>
                )}
              </li>
            ))}
          </ul>
        )}
        <form
          className="flex flex-wrap items-end gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            void addUser();
          }}
        >
          <Field label={t('svcForms.ftp.userName')}>
            <Input id="ftp-new-user" className="w-40" autoComplete="off" value={newName} onChange={(e) => setNewName(e.target.value)} dir="ltr" />
          </Field>
          <Field label={t('svcForms.ftp.password')}>
            <Input className="w-48" type="password" autoComplete="new-password" value={newPassword} onChange={(e) => setNewPassword(e.target.value)} />
          </Field>
          <Field label={t('svcForms.ftp.homeOptional')}>
            <Input
              className="w-48"
              placeholder={t('svcForms.ftp.homePlaceholder')}
              value={newHome}
              onChange={(e) => setNewHome(e.target.value)}
              dir="ltr"
            />
          </Field>
          <Button type="submit" size="sm" variant="primary" busy={isBusy('ftp-add-user')} disabled={!newName.trim() || !newPassword}>
            {!isBusy('ftp-add-user') && <Icon name="plus" size={14} />}
            {t('svcForms.ftp.addUser')}
          </Button>
        </form>
        <Hint className="text-xs">{t('svcForms.ftp.passwordsHint')}</Hint>
      </section>

      <section className="flex flex-col gap-3 border-t border-border/60 pt-5" aria-labelledby="ftp-settings">
        <h3 id="ftp-settings" className={SUBHEADING}>
          {t('svcForms.ftp.settings')}
        </h3>
        <Toggle label={t('svcForms.ftp.startWithAll')} checked={form.enabled} onChange={(on) => set('enabled', on)} />
        <div className="flex flex-wrap gap-3">
          <Field label={t('svcForms.ftp.port')}>
            <Input className="w-28" value={form.port} onChange={(e) => set('port', e.target.value)} inputMode="numeric" dir="ltr" />
          </Field>
          <Field label={t('svcForms.ftp.passiveFrom')}>
            <Input className="w-28" value={form.passiveStart} onChange={(e) => set('passiveStart', e.target.value)} inputMode="numeric" dir="ltr" />
          </Field>
          <Field label={t('svcForms.ftp.passiveTo')}>
            <Input className="w-28" value={form.passiveEnd} onChange={(e) => set('passiveEnd', e.target.value)} inputMode="numeric" dir="ltr" />
          </Field>
        </div>
        <Field label={t('svcForms.ftp.folder')}>
          <Input value={form.root} placeholder={info.projectsDir} onChange={(e) => set('root', e.target.value)} dir="ltr" />
        </Field>
        <Hint className="text-xs">{t('svcForms.ftp.folderHint', { dir: info.rootResolved })}</Hint>
        <Toggle label={t('svcForms.ftp.ftps')} checked={form.ftps} onChange={(on) => set('ftps', on)} />
        <Toggle label={t('svcForms.ftp.allowLan')} checked={form.allowLan} onChange={(on) => set('allowLan', on)} />
        <Hint className="text-xs">{t(lanHints.toggle)}</Hint>
        <Button busy={isBusy('ftp-save')} variant="primary" size="sm" className="w-fit" onClick={() => void save()}>
          {t('svcForms.ftp.save')}
        </Button>
      </section>
    </div>
  );
}
