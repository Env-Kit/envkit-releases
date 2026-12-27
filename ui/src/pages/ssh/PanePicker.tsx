/**
 * Servers → SSH split panes: what a new (empty) pane shows. "Same server again" first (Enter
 * takes it: Ctrl+Shift+D, Enter opens a second shell on the server you are on), then the recently
 * used saved sessions, or the ones matching what is typed. Escape puts the pane away again.
 */
import { useMemo, useState, type KeyboardEvent } from 'react';
import { useTranslation } from 'react-i18next';
import type { SshSession } from '@shared/ssh';
import { Icon } from '@/components/Icon';
import { IconButton, Input, Spinner } from '@/components/ui/primitives';
import { cn } from '@/lib/utils';

export interface PickItem {
  key: string;
  label: string;
  sub: string;
  same?: boolean;
  session?: SshSession;
}

/** The picker's list: the same server first, then recent sessions (or matches), at most 8. */
export function pickItems(sessions: readonly SshSession[], query: string, same: { label: string; sub: string } | null): PickItem[] {
  const q = query.trim().toLowerCase();
  const out: PickItem[] = [];
  if (same && !q) out.push({ key: 'same', label: same.label, sub: same.sub, same: true });
  const sub = (s: SshSession) => `${s.user}@${s.host}${s.port && s.port !== 22 ? `:${s.port}` : ''}`;
  const list = q
    ? sessions.filter((s) => `${s.name} ${s.host} ${s.user} ${s.group ?? ''}`.toLowerCase().includes(q))
    : [...sessions].sort((a, b) => (b.lastConnected ?? 0) - (a.lastConnected ?? 0) || a.name.localeCompare(b.name));
  for (const s of list.slice(0, 8 - out.length)) out.push({ key: s.id, label: s.name, sub: sub(s), session: s });
  return out;
}

export function PanePicker({
  sessions,
  same,
  busy,
  replacing,
  onPick,
  onCancel,
}: {
  sessions: readonly SshSession[];
  /** The server of the pane that was split. */
  same: { label: string; sub: string } | null;
  busy: boolean;
  /** Open session here: the pane's own connection ends when another one is picked. */
  replacing: boolean;
  onPick: (item: PickItem) => void;
  onCancel: () => void;
}) {
  const { t } = useTranslation();
  const [query, setQuery] = useState('');
  const [sel, setSel] = useState(0);
  const items = useMemo(() => pickItems(sessions, query, same), [sessions, query, same]);
  const current = Math.min(sel, Math.max(0, items.length - 1));
  const onKey = (e: KeyboardEvent) => {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      setSel(Math.max(0, Math.min(items.length - 1, current + (e.key === 'ArrowDown' ? 1 : -1))));
    } else if (e.key === 'Enter') {
      e.preventDefault();
      if (items[current] && !busy) onPick(items[current]);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onCancel();
    }
  };
  const listId = 'ssh-pick-list';
  return (
    <div className="ssh-pick" role="dialog" aria-label={t('ssh.pane.pickTitle')} onKeyDown={onKey}>
      <div className="ssh-pick-head">
        <span className="font-medium">{t('ssh.pane.pickTitle')}</span>
        <IconButton size="xs" label={t('ssh.cancel')} onClick={onCancel}>
          <Icon name="dismiss" size={14} />
        </IconButton>
      </div>
      <Input
        autoFocus
        controlSize="sm"
        value={query}
        onChange={(e) => {
          setQuery(e.target.value);
          setSel(0);
        }}
        placeholder={t('ssh.pane.search')}
        aria-label={t('ssh.pane.search')}
        role="combobox"
        aria-expanded
        aria-controls={listId}
        aria-activedescendant={items[current] ? `ssh-pick-${items[current].key}` : undefined}
        spellCheck={false}
      />
      {replacing && <p className="ssh-pick-note">{t('ssh.pane.replaceNote')}</p>}
      {!query && items.some((x) => !x.same) && <div className="ssh-pick-label">{t('ssh.pane.recent')}</div>}
      <div id={listId} role="listbox" className="ssh-pick-list" aria-label={t('ssh.pane.pickTitle')}>
        {items.map((x, i) => (
          <div
            key={x.key}
            id={`ssh-pick-${x.key}`}
            role="option"
            aria-selected={i === current}
            className={cn('ssh-pick-row', i === current && 'on')}
            onPointerEnter={() => setSel(i)}
            onClick={() => !busy && onPick(x)}
          >
            <Icon name={x.same ? 'duplicate' : 'terminal'} size={14} className="shrink-0 text-text-muted" />
            <span className="min-w-0 grow">
              <span className="ssh-trunc block text-sm">{x.same ? t('ssh.pane.sameServer') : x.label}</span>
              <span className="ssh-trunc ssh-ltr block text-2xs text-text-muted">{x.same ? `${x.label} · ${x.sub}` : x.sub}</span>
            </span>
            {i === current && (busy ? <Spinner /> : <kbd className="ssh-pick-kbd">Enter</kbd>)}
          </div>
        ))}
        {items.length === 0 && <p className="ssh-pick-note">{query ? t('ssh.pane.noMatch') : t('ssh.pane.empty')}</p>}
      </div>
    </div>
  );
}
