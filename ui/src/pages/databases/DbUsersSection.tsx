import { useCallback, useEffect, useRef, useState } from 'react';
import { Skeleton, SkeletonGroup } from '@/components/ui/Skeleton';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Modal } from '@/components/ui/Modal';
import { Badge, Button, Callout, Checkbox, Field, FieldError, Hint, IconButton, Input, NewDot, Section } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { useAction } from '@/lib/action';
import { dbTargetKey } from '@/lib/databases-cache';
import { envkit } from '@/lib/envkit';
import { useSeenFeature } from '@/lib/seen-feature';
import { useToast } from '@/lib/toast';
import {
  isProtectedDbUser,
  isValidDbUserName,
  isValidDbUserPassword,
  isValidMysqlHost,
  LOCAL_MYSQL_HOSTS,
  type DbUserEngine,
} from '@shared/db-user-rules';
import type { DbEngineDetails, DbUserGrant, DbUsersChange, DbUsersOverview, ManagedDbUser } from '@shared/ipc';
import { isSystemDatabase } from '@shared/system-databases';
import { ConfirmModal } from '@/components/ConfirmModal';
import { CopyButton } from '@/components/ui/CopyButton';
import { generateSharePassword } from '@shared/share-auth';

/** Generated database user passwords: 20 characters of a 57-symbol alphabet (~116 bits). */
const DB_USER_GENERATED_LENGTH = 20;
import type { DbServer } from './server-actions';

type Access = DbUserGrant['access'];
type HostChoice = 'local' | 'any' | 'custom';

/** The Users section of a MySQL/MariaDB or PostgreSQL server: dedicated users plus the system accounts. */
export function DbUsersSection({
  server,
  engine,
  onDetails,
}: {
  server: DbServer;
  engine: DbUserEngine;
  onDetails: (d: DbEngineDetails) => void;
}) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const toast = useToast();
  const { instance, label } = server;
  const [overview, setOverview] = useState<DbUsersOverview | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  // null = closed; 'new' = create; a user = edit.
  const [editing, setEditing] = useState<ManagedDbUser | 'new' | null>(null);
  const [deleting, setDeleting] = useState<ManagedDbUser | null>(null);
  // Keep the last name so the closing animation still has content to show.
  const lastDeleting = useRef('');
  if (deleting) lastDeleting.current = deleting.name;
  // Database users (new after 0.33.0-beta.65): one dot on the button, cleared on first use.
  const { seen, markSeen } = useSeenFeature('feat-db-users');

  // Reload whenever the page's own lists change (Reload button, a change made elsewhere).
  const signature = server.users.map((u) => `${u.name}${u.detail ?? ''}`).join(',');
  useEffect(() => {
    let cancelled = false;
    envkit.databases
      .users(engine, instance)
      .then((next) => {
        if (cancelled) return;
        setOverview(next);
        setLoadError(null);
      })
      .catch((err: unknown) => {
        if (!cancelled) setLoadError(err instanceof Error ? err.message : String(err));
      });
    return () => {
      cancelled = true;
    };
  }, [engine, instance, signature]);

  const apply = useCallback(
    (change: DbUsersChange) => {
      const { details, ...next } = change;
      setOverview(next);
      onDetails(details);
    },
    [onDetails],
  );

  const key = dbTargetKey(server);
  const remove = useCallback(
    (user: ManagedDbUser) =>
      runAction({
        key: `db-user-delete-${key}-${user.name}`,
        label: t('databases.dbUsers.delete'),
        successToast: false,
        run: async () => {
          apply(await envkit.databases.deleteUser(engine, user.name, instance));
          setDeleting(null);
          toast.success(t('databases.dbUsers.deleted', { name: user.name }));
        },
      }),
    [apply, engine, instance, key, runAction, t, toast],
  );

  const managed = overview?.users.filter((u) => !u.protected) ?? [];
  const system = overview?.users.filter((u) => u.protected) ?? [];
  const accessLabel = (access: Access) => t(ACCESS_LABELS[access]);

  return (
    <Section
      // The count is the users people made; system accounts are counted on their own line below.
      title={overview ? `${t('databases.users')} · ${managed.length}` : t('databases.users')}
      actions={
        <Button
          size="sm"
          onClick={() => {
            markSeen();
            setEditing('new');
          }}
        >
          <Icon name="plus" size={13} />
          {t('databases.dbUsers.newUser')}
          {!seen && <NewDot title={t('nav.newFeature')} />}
        </Button>
      }
    >
      {loadError ? (
        <Callout tone="danger" role="alert">{loadError}</Callout>
      ) : !overview ? (
        <SkeletonGroup label={t('common.loading')}><Skeleton className="h-16 rounded-lg" /></SkeletonGroup>
      ) : (
        <div className="flex flex-col gap-4">
          {managed.length === 0 ? (
            <p className="text-sm text-text-muted">{t('databases.dbUsers.empty')}</p>
          ) : (
            <ul className="flex flex-col divide-y divide-border">
              {managed.map((user) => (
                <li key={user.name} className="flex flex-wrap items-center gap-x-3 gap-y-2 py-2 first:pt-0 last:pb-0">
                  <div className="min-w-0 flex-1">
                    <p className="truncate font-mono text-sm text-foreground">
                      <bdi dir="ltr">
                        {user.name}
                        {user.hosts.length > 0 && (
                          <span className="text-text-muted"> @{user.hosts.join(', ')}</span>
                        )}
                      </bdi>
                    </p>
                    <div className="mt-1 flex flex-wrap gap-1.5">
                      {user.grants.length === 0 && !user.serverWide && (
                        <span className="text-xs text-text-muted">{t('databases.dbUsers.noAccess')}</span>
                      )}
                      {user.serverWide && <Badge tone="accent">{t('databases.dbUsers.serverWide')}</Badge>}
                      {user.grants.map((g) => (
                        <Badge key={g.database} tone={g.access === 'full' ? 'primary' : 'neutral'}>
                          <span className="font-mono" dir="ltr">{g.database}</span>
                          <span className="ms-1 text-text-muted">
                            {g.access === 'custom' ? t('databases.dbUsers.custom') : accessLabel(g.access)}
                          </span>
                        </Badge>
                      ))}
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-1.5">
                    <IconButton label={t('databases.dbUsers.edit')} onClick={() => setEditing(user)}>
                      <Icon name="edit" size={14} />
                    </IconButton>
                    <IconButton label={t('databases.dbUsers.delete')} tone="danger" onClick={() => setDeleting(user)}>
                      <Icon name="trash" size={14} />
                    </IconButton>
                  </div>
                </li>
              ))}
            </ul>
          )}

          {system.length > 0 && (
            <div>
              <p className="mb-1.5 text-xs text-text-muted">{t('databases.dbUsers.systemAccounts')} · {system.length}</p>
              <ul className="flex flex-wrap gap-1.5">
                {system.map((u) => (
                  <li key={u.name}>
                    <Badge tone="neutral">
                      <span className="font-mono" dir="ltr">
                        {u.kind === 'anonymous' ? (
                          <span className="italic">{t('databases.anonymousUser')}</span>
                        ) : (
                          u.name
                        )}
                        {u.hosts.length > 0 && <span className="text-text-muted"> @{u.hosts.join(', ')}</span>}
                      </span>
                      {u.kind === 'role' && <span className="ms-1 text-text-muted">{t('databases.roleTag')}</span>}
                    </Badge>
                  </li>
                ))}
              </ul>
              {system.some((u) => u.kind === 'anonymous') && (
                <p className="mt-2 text-xs text-text-muted">
                  {t('databases.anonymousUsersHint')}{' '}
                  <code dir="ltr" className="select-text font-mono">DROP USER ''@'localhost';</code>
                </p>
              )}
            </div>
          )}
        </div>
      )}

      <DbUserModal
        // A fresh form per opening: a typed password must not survive a close.
        key={editing === null ? 'closed' : editing === 'new' ? 'new' : editing.name}
        open={editing !== null}
        user={editing === 'new' ? null : editing}
        engine={engine}
        databases={server.databases}
        passwordsNotChecked={overview?.passwordsNotChecked === true}
        onClose={() => setEditing(null)}
        onSave={async (form) => {
          const isNew = editing === 'new';
          let ok = false;
          await runAction({
            key: `db-user-save-${key}-${form.name}`,
            label: t('databases.dbUsers.saving'),
            successToast: false,
            run: async () => {
              const change = isNew
                ? await envkit.databases.createUser(
                    engine,
                    { name: form.name, password: form.password, hosts: form.hosts, grants: form.grants },
                    instance,
                  )
                : await envkit.databases.updateUser(
                    engine,
                    form.name,
                    { ...(form.password ? { password: form.password } : {}), grants: form.grants },
                    instance,
                  );
              apply(change);
              ok = true;
              toast.success(t(isNew ? 'databases.dbUsers.created' : 'databases.dbUsers.updated', { name: form.name }));
            },
          });
          if (ok) setEditing(null);
        }}
      />

      <ConfirmModal
        awaitConfirm
        open={deleting !== null}
        title={t('databases.dbUsers.deleteTitle')}
        message={t('databases.dbUsers.deleteConfirm', { name: lastDeleting.current, engine: label })}
        confirmLabel={t('databases.dbUsers.delete')}
        onClose={() => setDeleting(null)}
        onConfirm={async () => {
          if (deleting) await remove(deleting);
        }}
      />
    </Section>
  );
}

const ACCESS_LABELS: Record<Access, string> = {
  full: 'databases.dbUsers.accessFull',
  read: 'databases.dbUsers.accessRead',
  custom: 'databases.dbUsers.accessCustom',
};

interface DbUserForm {
  name: string;
  password: string;
  hosts?: string[];
  grants: DbUserGrant[];
}

function DbUserModal({
  open,
  user,
  engine,
  databases,
  passwordsNotChecked,
  onClose,
  onSave,
}: {
  open: boolean;
  /** Null creates a new user. */
  user: ManagedDbUser | null;
  engine: DbUserEngine;
  databases: string[];
  passwordsNotChecked: boolean;
  onClose: () => void;
  onSave: (form: DbUserForm) => Promise<void>;
}) {
  const { t } = useTranslation();
  const [name, setName] = useState(user?.name ?? '');
  const [password, setPassword] = useState('');
  const [showPassword, setShowPassword] = useState(false);
  const { seen: generateSeen, markSeen: markGenerateSeen } = useSeenFeature('feat-db-user-generate-password');
  const [hostChoice, setHostChoice] = useState<HostChoice>('local');
  const [customHost, setCustomHost] = useState('');
  const [access, setAccess] = useState<Map<string, Access>>(
    () => new Map(user?.grants.map((g) => [g.database, g.access]) ?? []),
  );
  const [busy, setBusy] = useState(false);

  // The server's own databases, plus anything this user already has rights on (a pattern, say).
  const choices = [
    ...new Set([...databases.filter((db) => !isSystemDatabase(engine, db)), ...(user?.grants.map((g) => g.database) ?? [])]),
  ];

  const nameTyped = name.trim();
  const nameProblem =
    user || !nameTyped
      ? null
      : !isValidDbUserName(nameTyped)
        ? t('databases.dbUsers.nameInvalid')
        : isProtectedDbUser(engine, nameTyped)
          ? t('databases.dbUsers.nameReserved')
          : null;
  const passwordProblem = password && !isValidDbUserPassword(password) ? t('databases.dbUsers.passwordInvalid') : null;
  const hostProblem =
    !user && engine === 'mysql' && hostChoice === 'custom' && customHost.trim() && !isValidMysqlHost(customHost.trim())
      ? t('databases.dbUsers.hostInvalid')
      : null;
  const complete =
    Boolean(nameTyped) && (Boolean(user) || Boolean(password)) && (hostChoice !== 'custom' || Boolean(customHost.trim()));
  const canSave = complete && !nameProblem && !passwordProblem && !hostProblem;

  const toggle = (database: string, on: boolean) => {
    setAccess((prev) => {
      const next = new Map(prev);
      if (on) next.set(database, 'full');
      else next.delete(database);
      return next;
    });
  };

  const submit = async () => {
    if (!canSave || busy) return;
    setBusy(true);
    try {
      await onSave({
        name: nameTyped,
        password,
        hosts:
          user || engine !== 'mysql'
            ? undefined
            : hostChoice === 'local'
              ? [...LOCAL_MYSQL_HOSTS]
              : hostChoice === 'any'
                ? ['%']
                : [customHost.trim()],
        grants: [...access].map(([database, level]) => ({ database, access: level })),
      });
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      open={open}
      onClose={busy ? () => {} : onClose}
      title={user ? t('databases.dbUsers.editTitle', { name: user.name }) : t('databases.dbUsers.createTitle')}
      className="max-w-lg"
    >
      <form
        className="flex flex-col gap-4"
        autoComplete="off"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        {!user && (
          <Field label={t('databases.dbUsers.name')}>
            <Input
              dir="ltr"
              className="font-mono"
              autoFocus
              spellCheck={false}
              autoComplete="off"
              value={name}
              aria-invalid={Boolean(nameProblem)}
              onChange={(e) => setName(e.target.value)}
            />
            {nameProblem && <FieldError>{nameProblem}</FieldError>}
          </Field>
        )}

        <Field label={user ? t('databases.dbUsers.newPassword') : t('databases.dbUsers.password')}>
          <div className="flex items-center gap-2">
            <Input
              // Empty, it follows the page: the Arabic placeholder reads from the right.
              dir={password ? 'ltr' : undefined}
              className="font-mono"
              type={showPassword ? 'text' : 'password'}
              autoFocus={Boolean(user)}
              spellCheck={false}
              autoComplete="new-password"
              placeholder={user ? t('databases.dbUsers.keepPassword') : undefined}
              value={password}
              aria-invalid={Boolean(passwordProblem)}
              onChange={(e) => setPassword(e.target.value)}
            />
            <Button size="sm" variant="ghost" type="button" onClick={() => setShowPassword((v) => !v)}>
              {showPassword ? t('databases.dbUsers.hide') : t('databases.dbUsers.show')}
            </Button>
            <span className="relative">
              <Button
                size="sm"
                variant="outline"
                type="button"
                onClick={() => {
                  markGenerateSeen();
                  // Same generator as the share password: crypto-random, no look-alike characters,
                  // nothing a shell or SQL string needs escaped.
                  setPassword(generateSharePassword(DB_USER_GENERATED_LENGTH));
                  setShowPassword(true);
                }}
              >
                {t('databases.dbUsers.generate')}
              </Button>
              {!generateSeen && <NewDot title={t('nav.newFeature')} className="absolute -end-0.5 -top-0.5" />}
            </span>
            {password && <CopyButton value={password} label={t('databases.dbUsers.copyPassword')} toast={t('databases.dbUsers.passwordCopied')} />}
          </div>
          {passwordProblem && <FieldError>{passwordProblem}</FieldError>}
        </Field>

        {!user && engine === 'mysql' && (
          <Field label={t('databases.dbUsers.connectFrom')}>
            <Dropdown<HostChoice>
              value={hostChoice}
              onChange={setHostChoice}
              options={[
                { value: 'local', label: t('databases.dbUsers.hostLocal') },
                { value: 'any', label: t('databases.dbUsers.hostAny') },
                { value: 'custom', label: t('databases.dbUsers.hostCustom') },
              ]}
            />
            {hostChoice === 'custom' && (
              <Input
                dir="ltr"
                className="font-mono"
                spellCheck={false}
                placeholder="192.168.1.%"
                value={customHost}
                aria-invalid={Boolean(hostProblem)}
                onChange={(e) => setCustomHost(e.target.value)}
              />
            )}
            {hostProblem && <FieldError>{hostProblem}</FieldError>}
          </Field>
        )}
        {user && user.hosts.length > 0 && (
          <Hint className="text-xs">
            {t('databases.dbUsers.connectFrom')}:{' '}
            <span className="font-mono" dir="ltr">{user.hosts.join(', ')}</span>
          </Hint>
        )}

        <fieldset className="flex min-w-0 flex-col gap-2">
          <legend className="mb-1.5 text-sm text-text-secondary">{t('databases.dbUsers.databaseAccess')}</legend>
          {choices.length === 0 ? (
            <p className="text-sm text-text-muted">{t('databases.dbUsers.noDatabases')}</p>
          ) : (
            <ul className="flex max-h-56 flex-col gap-1 overflow-y-auto">
              {choices.map((database) => {
                const level = access.get(database);
                return (
                  <li key={database} className="flex items-center gap-2">
                    <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-2 text-sm text-foreground">
                      <Checkbox
                        checked={level !== undefined}
                        onChange={(e) => toggle(database, e.target.checked)}
                      />
                      <span className="truncate font-mono" dir="ltr">{database}</span>
                    </label>
                    {level !== undefined && (
                      <Dropdown<Access>
                        controlSize="sm"
                        className="w-40 shrink-0"
                        ariaLabel={t('databases.dbUsers.accessFor', { name: database })}
                        value={level}
                        onChange={(v) => setAccess((prev) => new Map(prev).set(database, v))}
                        options={[
                          { value: 'full', label: t(ACCESS_LABELS.full) },
                          { value: 'read', label: t(ACCESS_LABELS.read) },
                          ...(user?.grants.some((g) => g.database === database && g.access === 'custom')
                            ? [{ value: 'custom' as const, label: t(ACCESS_LABELS.custom) }]
                            : []),
                        ]}
                      />
                    )}
                  </li>
                );
              })}
            </ul>
          )}
        </fieldset>

        {user?.serverWide && <Hint className="text-xs">{t('databases.dbUsers.serverWideHint')}</Hint>}
        {engine === 'postgres' && <Hint className="text-xs">{t('databases.dbUsers.pgConnectHint')}</Hint>}
        {passwordsNotChecked && <Hint className="text-xs">{t('databases.dbUsers.passwordsNotChecked')}</Hint>}

        <div className="flex flex-wrap justify-end gap-2">
          <Button size="sm" variant="ghost" type="button" onClick={onClose} disabled={busy}>
            {t('common.cancel')}
          </Button>
          <Button size="sm" variant="primary" type="submit" busy={busy} disabled={!canSave}>
            {user ? t('databases.dbUsers.save') : t('databases.dbUsers.create')}
          </Button>
        </div>
      </form>
    </Modal>
  );
}
