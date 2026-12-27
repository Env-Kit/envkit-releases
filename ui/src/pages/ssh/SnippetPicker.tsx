/**
 * Servers → terminal → Snippets (Ctrl+Shift+P, Cmd+Shift+P on a Mac): a command palette over the
 * terminal. Search, pick a snippet, fill its variables, check the exact text in the preview, then
 * Enter inserts it at the prompt (Ctrl+Enter inserts and presses Enter; a snippet set to "Press
 * Enter after inserting" swaps the two). Esc goes back to the terminal. A Run of several lines asks
 * first, since each line would run.
 *
 * The text goes in as a paste (bracketed when the shell asks for it), so nothing runs before the
 * Enter. Only while the tab is connected.
 */
import { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { SshEnvTag, SshSession, SshSnippet, SshTabView } from '@shared/ssh';
import { Icon } from '@/components/Icon';
import { Button, Input, SearchInput } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { expandSnippet, needsConfirm, pickerAction, searchSnippets, snippetFields, snippetPickerKeys, snippetsFor, type SnippetContext } from '@/lib/ssh-snippets';
import { cn } from '@/lib/utils';
import { scopeLabel, SnippetEditor, SnippetManager } from './SnippetEditor';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));
const isMac = () => /Macintosh|Mac OS X/.test(navigator.userAgent);

/** `env`: the tab's environment tag; one treated like production (`warn`) confirms every Run. */
export function SnippetPicker({ view, env = null, connected, onSend, onClose }: { view: SshTabView; env?: SshEnvTag | null; connected: boolean; onSend: (text: string, run: boolean) => void; onClose: () => void }) {
  const { t, i18n } = useTranslation();
  const api = envkit.ssh;
  const [all, setAll] = useState<SshSnippet[] | null>(null);
  const [sessions, setSessions] = useState<SshSession[]>([]);
  const [groups, setGroups] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [q, setQ] = useState('');
  const [sel, setSel] = useState(0);
  const [values, setValues] = useState<Record<string, string>>({});
  const [confirm, setConfirm] = useState<string | null>(null);
  const [manage, setManage] = useState(false);
  const [creating, setCreating] = useState<number | null>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const mod = isMac() ? '⌘' : 'Ctrl';

  const load = () => {
    void api
      ?.snippets?.()
      .then((r) => {
        setAll(r.snippets);
        setError(null);
      })
      .catch((e) => {
        setAll([]);
        setError(errText(e));
      });
    void api
      ?.sessions()
      .then((r) => {
        setSessions(r.sessions);
        setGroups(r.groups);
      })
      .catch(() => {});
  };
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(load, []);

  const session = sessions.find((s) => s.id === view.sessionId) ?? null;
  const ctx: SnippetContext = { host: view.host, user: view.user, port: view.port, session: session?.name ?? view.name, cwd: view.cwd, home: view.home };
  const list = useMemo(() => searchSnippets(snippetsFor(all ?? [], { sessionId: view.sessionId, group: session?.group ?? null }), q), [all, view.sessionId, session?.group, q]);
  const cur = list[Math.min(sel, list.length - 1)] ?? null;
  const fields = useMemo(() => (cur ? snippetFields(cur.body, ctx) : []), [cur, ctx.cwd, ctx.home]); // eslint-disable-line react-hooks/exhaustive-deps
  // A new pick starts from its defaults.
  useEffect(() => {
    setValues(Object.fromEntries(fields.map((f) => [f.name, f.value])));
  }, [cur?.id, fields]);
  useEffect(() => setSel(0), [q]);
  const text = cur ? expandSnippet(cur.body, values, ctx) : '';

  const act = (kind: 'insert' | 'run') => {
    if (!cur || !connected || !text) return;
    if (needsConfirm(text, kind === 'run', !!env?.warn)) return setConfirm(text);
    onSend(text, kind === 'run');
  };

  const onKey = (e: React.KeyboardEvent) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (confirm !== null) setConfirm(null);
      else onClose();
    } else if (confirm === null && (e.key === 'ArrowDown' || e.key === 'ArrowUp') && (e.target as HTMLElement).closest('.ssh-snip-search')) {
      e.preventDefault();
      if (list.length) setSel((i) => (Math.min(i, list.length - 1) + (e.key === 'ArrowDown' ? 1 : list.length - 1)) % list.length);
    } else if (confirm === null && e.key === 'Enter' && !e.shiftKey && !e.altKey && (e.target as HTMLElement).tagName === 'INPUT') {
      e.preventDefault();
      if (cur) act(pickerAction(cur.run, e.ctrlKey || e.metaKey));
    }
  };

  const enterRuns = cur ? pickerAction(cur.run, false) === 'run' : false;
  const optionId = (s: SshSnippet) => `ssh-snip-${view.tab}-${s.id}`;
  return (
    <>
      <div className="ssh-snip-back" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
        <div className="ssh-snip" role="dialog" aria-modal="true" aria-label={t('ssh.snippets.title')} onKeyDown={onKey}>
          {confirm !== null ? (
            <div className="flex flex-col gap-3 p-4">
              <div className="ssh-card-head">
                <span className="ssh-card-ic" aria-hidden>
                  <Icon name="levelWarning" size={18} />
                </span>
                <h3 className="m-0 text-base font-semibold">{env?.warn ? t('ssh.snippets.confirmEnvTitle', { env: env.name }) : t('ssh.snippets.confirmTitle')}</h3>
              </div>
              {env?.warn && <p className="m-0 text-sm text-danger">{t('ssh.snippets.confirmEnvBody', { env: env.name, host: `${view.user}@${view.host}` })}</p>}
              {(!env?.warn || confirm.includes('\n')) && <p className="m-0 text-sm text-text-secondary">{t('ssh.snippets.confirmBody', { count: confirm.split('\n').length, host: `${view.user}@${view.host}` })}</p>}
              <pre className="ssh-fp ssh-ltr m-0 max-h-48 overflow-auto whitespace-pre-wrap" dir="ltr">
                {confirm}
              </pre>
              <div className="flex flex-wrap justify-end gap-2">
                <Button size="sm" onClick={() => setConfirm(null)}>
                  {t('ssh.cancel')}
                </Button>
                <Button size="sm" variant={env?.warn ? 'danger' : 'primary'} autoFocus onClick={() => onSend(confirm, true)}>
                  {env?.warn ? t('ssh.snippets.runOn', { env: env.name }) : t('ssh.snippets.run')}
                </Button>
              </div>
            </div>
          ) : (
            <>
              <div className="ssh-snip-search">
                <SearchInput
                  ref={searchRef}
                  autoFocus
                  value={q}
                  onChange={(e) => setQ(e.target.value)}
                  placeholder={t('ssh.snippets.search')}
                  aria-label={t('ssh.snippets.search')}
                  aria-controls={`ssh-snip-list-${view.tab}`}
                  aria-activedescendant={cur ? optionId(cur) : undefined}
                  controlSize="default"
                />
              </div>
              {error && (
                <p role="alert" className="m-0 px-4 py-2 text-sm text-danger">
                  {error}
                </p>
              )}
              {all !== null && list.length === 0 && !error ? (
                <p className="m-0 px-4 py-6 text-center text-sm text-text-secondary">{(all ?? []).length === 0 ? t('ssh.snippets.empty', { keys: snippetPickerKeys(isMac(), i18n.language) }) : t('ssh.snippets.noMatch')}</p>
              ) : (
                <ul id={`ssh-snip-list-${view.tab}`} role="listbox" className="ssh-snip-list" aria-label={t('ssh.snippets.title')}>
                  {list.map((s, i) => (
                    <li
                      key={s.id}
                      id={optionId(s)}
                      role="option"
                      aria-selected={s === cur}
                      className={cn('ssh-snip-item', s === cur && 'on')}
                      onMouseDown={(e) => e.preventDefault()}
                      onClick={() => {
                        setSel(i);
                        searchRef.current?.focus();
                      }}
                      onDoubleClick={() => act(pickerAction(s.run, false))}
                    >
                      <div className="min-w-0 grow">
                        <div className="ssh-trunc text-sm font-medium">{s.name}</div>
                        <div className="ssh-trunc text-xs text-text-muted">{s.description || <span className="ssh-mono ssh-ltr">{s.body.split('\n')[0]}</span>}</div>
                      </div>
                      {s.run && (
                        <span className="ssh-snip-scope" title={t('ssh.snippets.field.run')}>
                          <Icon name="play" size={11} />
                        </span>
                      )}
                      <span className="ssh-snip-scope">{scopeLabel(t, s.scope, sessions)}</span>
                    </li>
                  ))}
                </ul>
              )}
              {cur && (
                <div className="ssh-snip-detail">
                  {fields.length > 0 && (
                    <div className="ssh-snip-fields">
                      {fields.map((f) => (
                        <label key={f.name} className="flex flex-col gap-1 text-xs">
                          <span className="ssh-mono text-text-secondary">{f.name}</span>
                          <Input dir="ltr" controlSize="sm" value={values[f.name] ?? ''} onChange={(e) => setValues((v) => ({ ...v, [f.name]: e.target.value }))} spellCheck={false} />
                        </label>
                      ))}
                    </div>
                  )}
                  <pre className="ssh-fp ssh-ltr m-0 max-h-40 overflow-auto whitespace-pre-wrap" dir="ltr" aria-label={t('ssh.snippets.preview')}>
                    {text}
                  </pre>
                  {!connected && <p className="m-0 text-xs text-warning">{t('ssh.snippets.notConnected')}</p>}
                  <div className="flex flex-wrap items-center justify-end gap-2">
                    <Button size="sm" variant={enterRuns ? 'outline' : 'primary'} disabled={!connected || !text} onClick={() => act('insert')}>
                      {t('ssh.snippets.insert')}
                      <kbd className="ssh-kbd">{enterRuns ? `${mod}+Enter` : 'Enter'}</kbd>
                    </Button>
                    <Button size="sm" variant={enterRuns ? 'primary' : 'outline'} disabled={!connected || !text} onClick={() => act('run')}>
                      {t('ssh.snippets.run')}
                      <kbd className="ssh-kbd">{enterRuns ? 'Enter' : `${mod}+Enter`}</kbd>
                    </Button>
                  </div>
                </div>
              )}
              <div className="ssh-snip-foot">
                <Button size="sm" variant="ghost" onClick={() => setCreating(Date.now())}>
                  <Icon name="plus" size={14} />
                  {t('ssh.snippets.new')}
                </Button>
                <Button size="sm" variant="ghost" onClick={() => setManage(true)}>
                  <Icon name="settings" size={14} />
                  {t('ssh.snippets.manage')}
                </Button>
                <span className="grow" />
                <span className="text-2xs text-text-muted">{t('ssh.snippets.escHint')}</span>
              </div>
            </>
          )}
        </div>
      </div>
      {creating !== null && (
        <SnippetEditor
          key={creating}
          snippet={null}
          sessions={sessions}
          groups={groups}
          onClose={() => {
            setCreating(null);
            searchRef.current?.focus();
          }}
          onSaved={(s) => {
            load();
            setQ(s.name);
          }}
        />
      )}
      {manage && (
        <SnippetManager
          sessions={sessions}
          groups={groups}
          onClose={() => {
            setManage(false);
            searchRef.current?.focus();
          }}
          onChanged={load}
        />
      )}
    </>
  );
}
