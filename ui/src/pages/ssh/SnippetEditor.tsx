/**
 * Servers → terminal → Snippets: add or edit a command snippet (a side drawer), and the list of
 * every snippet (Manage). Stored by envkitd in `<data>/ssh/snippets.json` as plain text, so no
 * secrets in a snippet: the note under the body says so.
 */
import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { SshSession, SshSnippet, SshSnippetInput, SshSnippetScope } from '@shared/ssh';
import { ConfirmModal } from '@/components/ConfirmModal';
import { Icon } from '@/components/Icon';
import { Combobox } from '@/components/ui/Combobox';
import { Dropdown } from '@/components/ui/Dropdown';
import { Modal } from '@/components/ui/Modal';
import { Button, Field, IconButton, Input, SearchInput, Textarea, Toggle } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { BUILTIN_VARS, parseSnippet, searchSnippets, snippetPickerKeys } from '@/lib/ssh-snippets';
import { useToast } from '@/lib/toast';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));

/** `{{name}}` written in JSX, so i18next never sees the braces. */
export const VAR_EXAMPLE = '{{name}}';
export const VAR_DEFAULT_EXAMPLE = '{{name:default}}';

/** Where a snippet is offered, in words ("All servers", "Group: Prod", "Shop prod"). */
export function scopeLabel(t: (k: string, o?: Record<string, unknown>) => string, scope: SshSnippetScope, sessions: readonly SshSession[]): string {
  if (scope.kind === 'group') return t('ssh.snippets.scope.groupOf', { group: scope.group });
  if (scope.kind === 'session') return sessions.find((s) => s.id === scope.sessionId)?.name ?? t('ssh.snippets.scope.session');
  return t('ssh.snippets.scope.global');
}

export function SnippetEditor({ snippet, sessions, groups, initialScope, onClose, onSaved }: { snippet: SshSnippet | null; sessions: readonly SshSession[]; groups: readonly string[]; initialScope?: SshSnippetScope; onClose: () => void; onSaved: (s: SshSnippet) => void }) {
  const { t } = useTranslation();
  const api = envkit.ssh;
  const [f, setF] = useState<SshSnippetInput>(() => ({
    id: snippet?.id,
    name: snippet?.name ?? '',
    body: snippet?.body ?? '',
    description: snippet?.description ?? '',
    scope: snippet?.scope ?? initialScope ?? { kind: 'global' },
    run: snippet?.run ?? false,
  }));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const set = <K extends keyof SshSnippetInput>(k: K, v: SshSnippetInput[K]) => setF((x) => ({ ...x, [k]: v }));
  const vars = useMemo(() => parseSnippet(f.body), [f.body]);

  const save = async () => {
    if (!api?.saveSnippet) return;
    setBusy(true);
    setError(null);
    try {
      const saved = await api.saveSnippet({ ...f, name: f.name.trim(), description: f.description?.trim() || undefined });
      onSaved(saved);
      onClose();
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };

  const kind = f.scope.kind;
  const scopeOptions = [
    { value: 'global' as const, label: t('ssh.snippets.scope.global') },
    ...(groups.length > 0 || kind === 'group' ? [{ value: 'group' as const, label: t('ssh.snippets.scope.group') }] : []),
    ...(sessions.length > 0 || kind === 'session' ? [{ value: 'session' as const, label: t('ssh.snippets.scope.session') }] : []),
  ];
  const pickKind = (k: SshSnippetScope['kind']) =>
    set('scope', k === 'group' ? { kind: 'group', group: f.scope.kind === 'group' ? f.scope.group : groups[0] ?? '' } : k === 'session' ? { kind: 'session', sessionId: f.scope.kind === 'session' ? f.scope.sessionId : sessions[0]?.id ?? '' } : { kind: 'global' });
  const scopeOk = f.scope.kind === 'global' || (f.scope.kind === 'group' ? f.scope.group.trim() !== '' : f.scope.sessionId !== '');

  return (
    <Modal open onClose={onClose} title={snippet ? t('ssh.snippets.editTitle', { name: snippet.name }) : t('ssh.snippets.newTitle')} side>
      <form
        className="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <Field label={t('ssh.snippets.field.name')}>
          <Input autoFocus value={f.name} onChange={(e) => set('name', e.target.value)} placeholder={t('ssh.snippets.field.namePlaceholder')} maxLength={80} required />
        </Field>
        <Field label={t('ssh.snippets.field.body')}>
          <Textarea dir="ltr" className="ssh-mono min-h-32" value={f.body} onChange={(e) => set('body', e.target.value)} placeholder="tail -n 100 -f /var/log/nginx/error.log" spellCheck={false} rows={6} required />
        </Field>
        <div className="ssh-snip-vars text-xs text-text-muted">
          <p className="m-0">
            {t('ssh.snippets.varsHint')} <code className="ssh-mono">{VAR_EXAMPLE}</code> · <code className="ssh-mono">{VAR_DEFAULT_EXAMPLE}</code>
          </p>
          <p className="m-0">
            {t('ssh.snippets.builtins')} {BUILTIN_VARS.map((v) => `{{${v}}}`).join(' ')}
          </p>
          {vars.length > 0 && (
            <p className="m-0">
              {t('ssh.snippets.vars')}{' '}
              {vars.map((v) => (
                <code key={v.name} className="ssh-snip-var ssh-mono">
                  {v.name}
                  {v.def !== undefined ? ` = ${v.def}` : ''}
                </code>
              ))}
            </p>
          )}
          <p className="m-0">{t('ssh.snippets.plainText')}</p>
        </div>
        <Field label={t('ssh.snippets.field.description')}>
          <Input value={f.description ?? ''} onChange={(e) => set('description', e.target.value)} placeholder={t('ssh.optional')} maxLength={200} />
        </Field>
        <Field label={t('ssh.snippets.field.scope')} group>
          <Dropdown<SshSnippetScope['kind']> value={kind} options={scopeOptions} onChange={pickKind} ariaLabel={t('ssh.snippets.field.scope')} />
        </Field>
        {f.scope.kind === 'group' && (
          <Field label={t('ssh.field.group')}>
            <Combobox value={f.scope.group} onChange={(group) => set('scope', { kind: 'group', group })} options={groups.map((g) => ({ value: g }))} maxLength={60} />
          </Field>
        )}
        {f.scope.kind === 'session' && (
          <Field label={t('ssh.snippets.scope.session')} group>
            <Dropdown<string>
              value={f.scope.sessionId}
              options={sessions.map((s) => ({ value: s.id, label: s.name, hint: `${s.user}@${s.host}` }))}
              onChange={(id) => set('scope', { kind: 'session', sessionId: id })}
              ariaLabel={t('ssh.snippets.scope.session')}
            />
          </Field>
        )}
        <Toggle label={t('ssh.snippets.field.run')} checked={f.run} onChange={(v) => set('run', v)} />
        <p className="m-0 text-xs text-text-muted">{t('ssh.snippets.field.runHint')}</p>
        {error && (
          <p role="alert" className="m-0 text-sm text-danger">
            {error}
          </p>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          <Button type="button" onClick={onClose}>
            {t('ssh.cancel')}
          </Button>
          <Button type="submit" variant="primary" busy={busy} disabled={!f.name.trim() || !f.body.trim() || !scopeOk}>
            {t('ssh.save')}
          </Button>
        </div>
      </form>
    </Modal>
  );
}

/** Every snippet: search, edit, delete, new (from the picker's Manage and the Sessions ⋯ menu). */
export function SnippetManager({ sessions, groups, onClose, onChanged }: { sessions: readonly SshSession[]; groups: readonly string[]; onClose: () => void; onChanged?: () => void }) {
  const { t, i18n } = useTranslation();
  const toast = useToast();
  const api = envkit.ssh;
  const [list, setList] = useState<SshSnippet[] | null>(null);
  const [q, setQ] = useState('');
  const [editing, setEditing] = useState<{ snippet: SshSnippet | null; key: number } | null>(null);
  const [deleting, setDeleting] = useState<SshSnippet | null>(null);
  const load = () =>
    void api
      ?.snippets?.()
      .then((r) => setList(r.snippets))
      .catch((e) => {
        setList([]);
        toast.error(errText(e), { reported: false });
      });
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(load, []);
  const shown = useMemo(() => searchSnippets([...(list ?? [])].sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base' })), q), [list, q]);

  return (
    <>
      <Modal open={editing === null && deleting === null} onClose={onClose} title={t('ssh.snippets.title')} className="max-w-xl" guardChanges={false}>
        <div className="flex flex-col gap-3">
          <div className="flex items-center gap-2">
            <div className="grow">
              <SearchInput value={q} onChange={(e) => setQ(e.target.value)} placeholder={t('ssh.snippets.search')} aria-label={t('ssh.snippets.search')} controlSize="default" />
            </div>
            <Button size="sm" variant="primary" onClick={() => setEditing({ snippet: null, key: Date.now() })}>
              <Icon name="plus" size={14} />
              {t('ssh.snippets.new')}
            </Button>
          </div>
          {list !== null && shown.length === 0 ? (
            <p className="m-0 py-6 text-center text-sm text-text-secondary">{list.length === 0 ? t('ssh.snippets.empty', { keys: snippetPickerKeys(/Macintosh|Mac OS X/.test(navigator.userAgent), i18n.language) }) : t('ssh.snippets.noMatch')}</p>
          ) : (
            <ul className="ssh-snip-manage" aria-label={t('ssh.snippets.title')}>
              {shown.map((s) => (
                <li key={s.id}>
                  <div className="min-w-0 grow">
                    <div className="ssh-trunc text-sm font-medium">{s.name}</div>
                    <div className="ssh-trunc ssh-mono ssh-ltr text-xs text-text-muted">{s.body.split('\n')[0]}</div>
                  </div>
                  <span className="ssh-snip-scope">{scopeLabel(t, s.scope, sessions)}</span>
                  <IconButton size="xs" label={t('ssh.snippets.edit', { name: s.name })} onClick={() => setEditing({ snippet: s, key: Date.now() })}>
                    <Icon name="edit" size={14} />
                  </IconButton>
                  <IconButton size="xs" tone="danger" label={t('ssh.snippets.delete', { name: s.name })} onClick={() => setDeleting(s)}>
                    <Icon name="trash" size={14} />
                  </IconButton>
                </li>
              ))}
            </ul>
          )}
          <div className="flex justify-end">
            <Button onClick={onClose}>{t('ssh.close')}</Button>
          </div>
        </div>
      </Modal>
      {editing && (
        <SnippetEditor
          key={editing.key}
          snippet={editing.snippet}
          sessions={sessions}
          groups={groups}
          onClose={() => setEditing(null)}
          onSaved={() => {
            toast.success(t('ssh.snippets.saved'));
            load();
            onChanged?.();
          }}
        />
      )}
      <ConfirmModal
        open={deleting !== null}
        onClose={() => setDeleting(null)}
        title={t('ssh.snippets.deleteTitle')}
        message={t('ssh.snippets.deleteBody', { name: deleting?.name ?? '' })}
        confirmLabel={t('ssh.delete')}
        onConfirm={async () => {
          if (!deleting) return;
          try {
            await api?.deleteSnippet?.(deleting.id);
            toast.success(t('ssh.snippets.deleted'));
            load();
            onChanged?.();
          } catch (e) {
            toast.error(errText(e), { reported: false });
          }
          setDeleting(null);
        }}
      />
    </>
  );
}
