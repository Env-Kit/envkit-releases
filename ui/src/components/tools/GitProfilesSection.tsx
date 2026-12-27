import { memo, useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { GitConfigChange, GitProfile, GitProfileInfo, GitProfileList } from '@shared/ipc';
import { Badge, Button, Checkbox, Empty, Field, Hint, Input, SegmentedControl, Spinner } from '@/components/ui/primitives';
import { CopyButton } from '@/components/ui/CopyButton';
import { Modal } from '@/components/ui/Modal';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import { Icon } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import { initialKeyChoice, planSiteChanges, profileLabel, readyForKey, type SshKeyChoice } from '@/lib/git-profiles';
import { prettifyError } from '@/lib/pretty-error';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { useConfirm } from '@/lib/use-confirm';
import { cn } from '@/lib/utils';

const EMPTY: GitProfile = { id: '', label: '', userName: '', userEmail: '', sshKey: '', signingKey: '', pattern: '' };
const GITHUB_NEW_KEY = 'https://github.com/settings/ssh/new';

/** The before/after of a global git config change, shown before the user confirms it. */
export function GitConfigChanges({ changes }: { changes: GitConfigChange[] }) {
  const { t } = useTranslation();
  const val = (v: string | null) =>
    v === null ? <span className="text-text-muted">{t('gitProfiles.notSet')}</span> : <span className="font-mono">{v}</span>;
  return (
    <table className="w-full text-start text-xs">
      <thead className="text-text-muted">
        <tr>
          <th className="py-1 pe-3 text-start font-medium">{t('gitProfiles.key')}</th>
          <th className="py-1 pe-3 text-start font-medium">{t('gitProfiles.before')}</th>
          <th className="py-1 text-start font-medium">{t('gitProfiles.after')}</th>
        </tr>
      </thead>
      <tbody>
        {changes.map((c) => (
          <tr key={c.key} className="border-t border-border/60 align-top">
            <td className="py-1.5 pe-3 font-mono">{c.key}</td>
            <td className="py-1.5 pe-3 [overflow-wrap:anywhere]">{val(c.before)}</td>
            <td className="py-1.5 [overflow-wrap:anywhere]">{val(c.after)}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

/** Shown in the form's modal after Save when a key was just made: add it on GitHub (or GitLab/Bitbucket). */
function AddKeyStep({ path, publicKey, onDone }: { path: string; publicKey: string; onDone: () => void }) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-3 text-sm">
      <p className="text-text-secondary">{t('gitProfiles.nextBody')}</p>
      <code className="block max-h-28 overflow-auto rounded bg-background/60 px-2 py-1.5 font-mono text-xs [overflow-wrap:anywhere]">
        {publicKey}
      </code>
      <Hint className="text-xs [overflow-wrap:anywhere]">{t('gitProfiles.generated', { path })}</Hint>
      <div className="flex flex-wrap justify-end gap-2 pt-1">
        <CopyButton value={publicKey} toast={t('gitProfiles.copied')} size="default" variant="outline">
          {t('gitProfiles.copyPublicKey')}
        </CopyButton>
        <Button variant="outline" onClick={() => void envkit.shell.openExternal(GITHUB_NEW_KEY)}>
          <Icon name="external" size={13} />
          {t('gitProfiles.openGithub')}
        </Button>
        <Button variant="primary" onClick={onDone}>
          {t('gitProfiles.done')}
        </Button>
      </div>
    </div>
  );
}

function ProfileForm({
  initial,
  sshDir,
  onClose,
  onSaved,
}: {
  initial: GitProfile;
  sshDir: string;
  onClose: () => void;
  onSaved: (list: GitProfileList) => void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const isNew = !initial.id;
  const [p, setP] = useState<GitProfile>(initial);
  const [choice, setChoice] = useState<SshKeyChoice>(initialKeyChoice(initial.sshKey, isNew));
  const [more, setMore] = useState(Boolean(initial.signingKey || initial.pattern));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [created, setCreated] = useState<{ path: string; publicKey: string } | null>(null);
  const [step, setStep] = useState<'form' | 'addKey'>('form');
  const set = (k: keyof GitProfile) => (e: { target: { value: string } }) => setP((x) => ({ ...x, [k]: e.target.value }));

  const pick = async () => {
    const f = await envkit.dialog.pickFile();
    if (f) setP((x) => ({ ...x, sshKey: f }));
  };
  const save = async () => {
    setError('');
    const label = profileLabel(p.label, p.userEmail, p.userName);
    let sshKey = choice === 'existing' ? (p.sshKey ?? '') : '';
    let key = created;
    setBusy(true);
    try {
      if (choice === 'create') {
        // A key made by an earlier Save that then failed is reused, never made twice.
        if (!key) {
          if (!readyForKey(p.userName, p.userEmail)) {
            setError(t('gitProfiles.needNameEmail'));
            return;
          }
          key = await envkit.gitProfiles!.generateKey(label, p.userEmail.trim() || undefined);
          setCreated(key);
        }
        sshKey = key.path;
      }
      onSaved(await envkit.gitProfiles!.save({ ...p, label, sshKey }));
      toast.success(t('gitProfiles.saved'));
      if (choice === 'create' && key) setStep('addKey');
      else onClose();
    } catch (e) {
      setError(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };

  if (step === 'addKey' && created) {
    return (
      <Modal open onClose={onClose} guardChanges={false} title={t('gitProfiles.nextTitle')} className="max-w-lg">
        <AddKeyStep path={created.path} publicKey={created.publicKey} onDone={onClose} />
      </Modal>
    );
  }

  return (
    <Modal open onClose={onClose} title={isNew ? t('gitProfiles.add') : t('gitProfiles.editTitle')} className="max-w-lg">
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <div className="grid gap-3 sm:grid-cols-2">
          <Field label={t('gitProfiles.userName')}>
            <Input value={p.userName} onChange={set('userName')} autoComplete="off" autoFocus />
          </Field>
          <Field label={t('gitProfiles.userEmail')}>
            <Input value={p.userEmail} onChange={set('userEmail')} type="email" autoComplete="off" />
          </Field>
        </div>
        <Field label={t('gitProfiles.label')}>
          <Input value={p.label} onChange={set('label')} placeholder={p.userEmail.trim() || t('gitProfiles.labelPlaceholder')} />
        </Field>
        <Field label={t('gitProfiles.sshKey')} group>
          <SegmentedControl<SshKeyChoice>
            aria-label={t('gitProfiles.sshKey')}
            value={choice}
            onChange={setChoice}
            options={[
              { value: 'create', label: t('gitProfiles.sshCreate') },
              { value: 'existing', label: t('gitProfiles.sshExisting') },
              { value: 'none', label: t('gitProfiles.sshNone') },
            ]}
          />
          {choice === 'create' && <Hint className="text-xs">{t('gitProfiles.sshCreateHint', { dir: sshDir })}</Hint>}
          {choice === 'existing' && (
            <>
              <div className="flex gap-2">
                <Input
                  aria-label={t('gitProfiles.sshKeyPath')}
                  value={p.sshKey ?? ''}
                  onChange={set('sshKey')}
                  className="min-w-0 flex-1 font-mono text-xs"
                />
                <Button type="button" variant="outline" onClick={() => void pick()}>
                  {t('gitProfiles.sshKeyPick')}
                </Button>
              </div>
              <Hint className="text-xs">{t('gitProfiles.sshKeyHint')}</Hint>
            </>
          )}
          {choice === 'none' && <Hint className="text-xs">{t('gitProfiles.sshNoneHint')}</Hint>}
        </Field>
        <div>
          <Button type="button" size="sm" variant="ghost" aria-expanded={more} onClick={() => setMore((m) => !m)} className="px-0 hover:bg-transparent hover:text-foreground">
            <Icon name={more ? 'chevronDown' : 'chevronRight'} size={13} className={cn(!more && 'rtl:-scale-x-100')} />
            {t('gitProfiles.moreOptions')}
          </Button>
        </div>
        {more && (
          <>
            <Field label={t('gitProfiles.signingKey')}>
              <Input value={p.signingKey ?? ''} onChange={set('signingKey')} className="font-mono text-xs" />
            </Field>
            <Hint className="-mt-2 text-xs">{t('gitProfiles.signingKeyHint')}</Hint>
            <Field label={t('gitProfiles.pattern')}>
              <Input dir="ltr" value={p.pattern ?? ''} onChange={set('pattern')} placeholder="github.com/acme/*" className="font-mono text-xs" />
            </Field>
            <Hint className="-mt-2 text-xs">{t('gitProfiles.patternHint')}</Hint>
          </>
        )}
        {error && (
          <p role="alert" className="text-sm text-danger">
            {error}
          </p>
        )}
        <div className="flex justify-end gap-2 pt-1">
          <Button type="button" variant="ghost" onClick={onClose}>
            {t('gitProfiles.cancel')}
          </Button>
          <Button type="submit" variant="primary" busy={busy}>
            {t('gitProfiles.save')}
          </Button>
        </div>
      </form>
    </Modal>
  );
}

interface SiteRow {
  name: string;
  /** The label of another profile this site uses now, if any. */
  other: string | null;
}

/** "Use for sites…": tick the sites that commit with this profile; unticking one puts its Git config back. */
function SitesPicker({ p, onClose, onDone }: { p: GitProfileInfo; onClose: () => void; onDone: () => Promise<void> }) {
  const { t } = useTranslation();
  const toast = useToast();
  const { status } = useStore();
  const api = envkit.gitProfiles!;
  const [rows, setRows] = useState<SiteRow[] | null>(null);
  const [checked, setChecked] = useState<Set<string>>(() => new Set(p.sites));
  const [busy, setBusy] = useState(false);
  const [errors, setErrors] = useState<string[]>([]);
  const names = (status?.sites ?? []).map((s) => s.name);
  const namesKey = names.join('\n');

  useEffect(() => {
    let live = true;
    // Only sites with a Git repository can take a profile: ask each one once, in parallel.
    void Promise.all(
      namesKey
        .split('\n')
        .filter(Boolean)
        .map(async (name): Promise<SiteRow | null> => {
          try {
            const id = await api.siteIdentity(name);
            if (!id.repo) return null;
            const other = id.applied && id.applied.id !== p.id ? (id.applied.label ?? id.applied.id) : null;
            return { name, other };
          } catch {
            return null;
          }
        }),
    ).then((r) => {
      if (live) setRows(r.filter((x): x is SiteRow => x !== null));
    });
    return () => {
      live = false;
    };
  }, [api, namesKey, p.id]);

  const toggle = (name: string, on: boolean) =>
    setChecked((s) => {
      const next = new Set(s);
      if (on) next.add(name);
      else next.delete(name);
      return next;
    });

  // Only sites listed here count: the engine names a repository outside the sites list differently.
  const listed = (s: string) => rows?.some((r) => r.name === s) ?? false;
  const { apply, revert } = planSiteChanges(new Set([...checked].filter(listed)), p.sites.filter(listed));
  const save = async () => {
    setBusy(true);
    const failed: string[] = [];
    for (const name of apply) {
      try {
        await api.applyToSite(name, p.id);
      } catch (e) {
        failed.push(`${name}: ${prettifyError(e)}`);
      }
    }
    for (const name of revert) {
      try {
        await api.revertSite(name);
      } catch (e) {
        failed.push(`${name}: ${prettifyError(e)}`);
      }
    }
    await onDone();
    setBusy(false);
    if (failed.length) {
      setErrors(failed);
      return;
    }
    toast.success(t('gitProfiles.sitesUpdated'));
    onClose();
  };

  return (
    <Modal open onClose={onClose} guardChanges={false} title={t('gitProfiles.sitesTitle', { label: p.label })} className="max-w-lg">
      <div className="flex flex-col gap-3 text-sm">
        <p className="text-text-secondary">{t('gitProfiles.sitesBody')}</p>
        {rows === null ? (
          <Spinner />
        ) : rows.length === 0 ? (
          <Empty>{t('gitProfiles.sitesNone')}</Empty>
        ) : (
          <ul className="flex max-h-72 flex-col gap-1 overflow-auto">
            {rows.map((r) => (
              <li key={r.name}>
                <label className="flex cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 hover:bg-surface/60">
                  <Checkbox checked={checked.has(r.name)} disabled={busy} onChange={(e) => toggle(r.name, e.target.checked)} />
                  <span className="min-w-0 flex-1 truncate">{r.name}</span>
                  {r.other && <span className="text-xs text-text-muted">{t('gitProfiles.sitesOther', { label: r.other })}</span>}
                </label>
              </li>
            ))}
          </ul>
        )}
        {errors.length > 0 && (
          <ul role="alert" className="flex flex-col gap-1 text-xs text-danger">
            {errors.map((e) => (
              <li key={e} className="[overflow-wrap:anywhere]">
                {e}
              </li>
            ))}
          </ul>
        )}
        <div className="flex justify-end gap-2 pt-1">
          <Button variant="ghost" onClick={onClose}>
            {t('gitProfiles.cancel')}
          </Button>
          <Button variant="primary" busy={busy} disabled={apply.length + revert.length === 0} onClick={() => void save()}>
            {t('gitProfiles.save')}
          </Button>
        </div>
      </div>
    </Modal>
  );
}

function ProfileCard({
  p,
  onEdit,
  onRemove,
  onDefault,
  onSites,
}: {
  p: GitProfileInfo;
  onEdit: () => void;
  onRemove: () => void;
  onDefault: () => void;
  onSites: () => void;
}) {
  const { t } = useTranslation();
  const keyName = p.sshKey ? (p.sshKey.split(/[\\/]/).pop() ?? p.sshKey) : '';
  return (
    <li className="flex flex-col gap-2 rounded-lg border border-border bg-surface/30 p-3">
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-medium">{p.label}</span>
        {p.isDefault && <Badge tone="primary">{t('gitProfiles.usedEverywhere')}</Badge>}
        {p.pattern && <Badge tone="neutral" className="font-mono">{p.pattern}</Badge>}
        <div className="ms-auto flex items-center gap-1">
          <Button size="sm" variant="outline" onClick={onSites}>
            {t('gitProfiles.useForSites')}
          </Button>
          <Button size="sm" variant="ghost" onClick={onDefault}>
            {p.isDefault ? t('gitProfiles.stopEverywhere') : t('gitProfiles.useEverywhere')}
          </Button>
          <OverflowMenu
            size="sm"
            label={t('gitProfiles.more', { label: p.label })}
            items={[
              { id: 'edit', label: t('gitProfiles.edit'), icon: 'edit', onSelect: onEdit },
              { id: 'remove', label: t('gitProfiles.remove'), icon: 'trash', danger: true, onSelect: onRemove },
            ]}
          />
        </div>
      </div>
      <p className="text-sm text-text-secondary">
        {p.userName} <span className="font-mono">&lt;{p.userEmail}&gt;</span>
      </p>
      {p.sshKey && (
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <Icon name="lock" size={12} className="shrink-0 text-text-muted" />
          <span className={cn('min-w-0 truncate font-mono', !p.sshKeyExists && 'text-danger')} title={p.sshKey}>
            {keyName}
            {!p.sshKeyExists && ` — ${t('gitProfiles.keyMissing')}`}
          </span>
          {p.publicKey ? (
            <CopyButton value={p.publicKey} label={t('gitProfiles.copyPublicKey')} toast={t('gitProfiles.copied')} iconSize={12} />
          ) : (
            p.sshKeyExists && <span className="text-text-muted">{t('gitProfiles.noPublicKey')}</span>
          )}
        </div>
      )}
      {p.sites.length > 0 && <p className="text-xs text-text-muted">{t('gitProfiles.usedBy', { sites: p.sites.join(', ') })}</p>}
    </li>
  );
}

/** Tools → Git profiles (#212): one Git identity per account, used for some sites or everywhere. */
export const GitProfilesSection = memo(function GitProfilesSection() {
  const { t } = useTranslation();
  const toast = useToast();
  const { confirm, dialog } = useConfirm();
  const [list, setList] = useState<GitProfileList | null>(null);
  const [loadError, setLoadError] = useState('');
  const [editing, setEditing] = useState<GitProfile | null>(null);
  const [sitesFor, setSitesFor] = useState<GitProfileInfo | null>(null);
  const [pending, setPending] = useState<{ p: GitProfileInfo; clear: boolean; changes: GitConfigChange[]; path: string } | null>(
    null,
  );
  const [busy, setBusy] = useState(false);
  const api = envkit.gitProfiles;

  const load = useCallback(async () => {
    if (!api) return;
    try {
      setList(await api.list());
      setLoadError('');
    } catch (e) {
      setLoadError(prettifyError(e));
    }
  }, [api]);
  useEffect(() => {
    void load();
  }, [load]);

  if (!api) return null;
  if (loadError) return <Empty tone="danger">{loadError}</Empty>;
  if (!list) return <Spinner />;

  const remove = async (p: GitProfileInfo) => {
    const ok = await confirm({
      title: t('gitProfiles.remove'),
      message: t('gitProfiles.removeConfirm', { label: p.label }),
      confirmLabel: t('gitProfiles.remove'),
    });
    if (!ok) return;
    try {
      setList(await api.remove(p.id));
    } catch (e) {
      toast.error(prettifyError(e));
    }
  };
  const askDefault = async (p: GitProfileInfo) => {
    try {
      const r = p.isDefault ? await api.clearDefault(false) : await api.setDefault(p.id, false);
      setPending({ p, clear: p.isDefault, changes: r.changes, path: r.configPath });
    } catch (e) {
      toast.error(prettifyError(e));
    }
  };
  const applyDefault = async () => {
    if (!pending) return;
    setBusy(true);
    try {
      if (pending.clear) await api.clearDefault(true);
      else await api.setDefault(pending.p.id, true);
      toast.success(pending.clear ? t('gitProfiles.defaultCleared') : t('gitProfiles.defaultSet', { label: pending.p.label }));
      setPending(null);
      await load();
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy(false);
    }
  };
  const add = () => setEditing({ ...EMPTY });

  return (
    <div className="flex flex-col gap-4">
      {list.profiles.length === 0 ? (
        <Empty
          action={
            <Button variant="primary" onClick={add}>
              <Icon name="plus" size={14} />
              {t('gitProfiles.createFirst')}
            </Button>
          }
        >
          {t('gitProfiles.empty')}
        </Empty>
      ) : (
        <>
          <div className="flex items-center justify-between gap-3">
            <Hint>{t('gitProfiles.intro')}</Hint>
            <Button variant="primary" onClick={add}>
              <Icon name="plus" size={14} />
              {t('gitProfiles.add')}
            </Button>
          </div>
          <ul className="flex flex-col gap-2">
            {list.profiles.map((p) => (
              <ProfileCard
                key={p.id}
                p={p}
                onEdit={() => setEditing({ ...p })}
                onRemove={() => void remove(p)}
                onDefault={() => void askDefault(p)}
                onSites={() => setSitesFor(p)}
              />
            ))}
          </ul>
        </>
      )}
      {editing && <ProfileForm initial={editing} sshDir={list.sshDir} onClose={() => setEditing(null)} onSaved={setList} />}
      {sitesFor && <SitesPicker p={sitesFor} onClose={() => setSitesFor(null)} onDone={load} />}
      {pending && (
        <Modal
          open
          onClose={() => setPending(null)}
          guardChanges={false}
          title={
            pending.clear
              ? t('gitProfiles.clearDefaultTitle', { label: pending.p.label })
              : t('gitProfiles.defaultTitle', { label: pending.p.label })
          }
          className="max-w-lg"
        >
          <div className="flex flex-col gap-3 text-sm">
            {pending.changes.length === 0 ? (
              <p>{t('gitProfiles.defaultNoChanges', { path: pending.path })}</p>
            ) : (
              <>
                <p className="text-text-secondary">
                  {pending.clear ? t('gitProfiles.clearDefaultBody', { path: pending.path }) : t('gitProfiles.defaultBody', { path: pending.path })}
                </p>
                <GitConfigChanges changes={pending.changes} />
              </>
            )}
            <div className="flex justify-end gap-2 pt-1">
              <Button variant="ghost" onClick={() => setPending(null)}>
                {t('gitProfiles.cancel')}
              </Button>
              <Button variant="primary" busy={busy} onClick={() => void applyDefault()}>
                {pending.clear ? t('gitProfiles.stopEverywhere') : t('gitProfiles.useEverywhere')}
              </Button>
            </div>
          </div>
        </Modal>
      )}
      {dialog}
    </div>
  );
});
