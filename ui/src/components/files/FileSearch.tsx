/**
 * Files and Servers → search by name below the folder shown, in the place of the file list:
 * Enter searches, the arrow keys go through the results, Enter (or a click) opens a folder or
 * goes to a file in its folder, Esc goes back to the list and ends a search under way.
 */
import { useEffect, useRef, type KeyboardEvent } from 'react';
import { useTranslation } from 'react-i18next';
import type { FilesSearchHit } from '@shared/files';
import { FileIcon } from '@/components/files/FileIcon';
import { Icon } from '@/components/Icon';
import { Button, IconButton, NewDot, Spinner } from '@/components/ui/primitives';
import { SEARCH_FEATURE, type FileSearch as Search, type FileSearchState } from '@/lib/file-search';
import { useSeenFeature } from '@/lib/seen-feature';
import { cn } from '@/lib/utils';

/** A path inside a sentence: left to right in every language. */
const iso = (path: string) => `\u2066${path}\u2069`;

/** The folder a result is in, below the folder searched ('' for the folder itself). */
const parentOf = (h: FilesSearchHit) => h.rel.slice(0, Math.max(0, h.rel.length - h.name.length)).replace(/[\\/]$/, '');

/** Opens the search; the dot shows until it was opened once. */
export function SearchButton({ size, iconSize, shortcut, pressed, disabled, onClick }: { size: 'xs' | 'sm'; iconSize: number; shortcut: string; pressed: boolean; disabled?: boolean; onClick: () => void }) {
  const { t } = useTranslation();
  const { seen, markSeen } = useSeenFeature(SEARCH_FEATURE);
  // Opened by its button or its key.
  useEffect(() => {
    if (pressed) markSeen();
  }, [pressed, markSeen]);
  return (
    <span className="relative inline-flex">
      <IconButton
        size={size}
        label={`${t('files.search.title')} (${shortcut})`}
        aria-pressed={pressed}
        className={cn(pressed && 'fv-pressed')}
        disabled={disabled}
        onClick={onClick}
      >
        <Icon name="search" size={iconSize} />
      </IconButton>
      {!seen && <NewDot className="pointer-events-none absolute -end-0.5 -top-0.5" title={t('nav.newFeature')} />}
    </span>
  );
}

/** Why the list is not everything there is (null: it is). */
function incomplete(s: FileSearchState, t: (k: string, o?: Record<string, unknown>) => string): string | null {
  switch (s.end) {
    case 'results':
      return t('files.search.limitResults');
    case 'folders':
      return t('files.search.limitFolders');
    case 'time':
      return t('files.search.limitTime');
    case 'canceled':
      return t('files.search.stopped');
    case 'failed':
      return t('files.search.failed', { error: s.error ?? '' });
    default:
      return null;
  }
}

export function FileSearch({ search, here, onGo, onClose }: { search: Search; here: string | null; onGo: (h: FilesSearchHit) => void; onClose: () => void }) {
  const { t } = useTranslation();
  const input = useRef<HTMLInputElement | null>(null);
  const list = useRef<HTMLUListElement | null>(null);
  const { state: s } = search;
  const running = !!s && !s.end;
  useEffect(() => {
    input.current?.focus();
    input.current?.select();
  }, []);
  // Closed in any way (a result chosen, Esc, the server gone): nothing goes on behind it.
  const { stop } = search;
  useEffect(() => stop, [stop]);

  const rows = () => [...(list.current?.querySelectorAll<HTMLButtonElement>('button') ?? [])];
  const onKeyDown = (e: KeyboardEvent) => {
    // An input method's own keys: its Escape and arrows are not the search's.
    if (e.nativeEvent.isComposing) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onClose();
      return;
    }
    if (e.ctrlKey || e.metaKey || e.altKey || !['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(e.key)) return;
    const all = rows();
    const at = all.indexOf(document.activeElement as HTMLButtonElement);
    const inInput = document.activeElement === input.current;
    // In the field, Home and End move the caret; from a button they mean nothing here.
    if (at < 0 && !(inInput && e.key === 'ArrowDown')) return;
    e.preventDefault();
    const to = e.key === 'ArrowDown' ? at + 1 : e.key === 'ArrowUp' ? at - 1 : e.key === 'Home' ? 0 : all.length - 1;
    if (to < 0) input.current?.focus();
    else all[Math.min(to, all.length - 1)]?.focus();
  };
  const note = s ? incomplete(s, t) : null;
  return (
    <div className="fs" role="search" aria-label={t('files.search.title')} onKeyDown={onKeyDown}>
      <form
        className="fs-bar"
        onSubmit={(e) => {
          e.preventDefault();
          if (here) search.run(here);
        }}
      >
        <div className="ssh-filter fs-field">
          <Icon name="search" size={13} aria-hidden />
          <input ref={input} type="search" dir="auto" maxLength={255} value={search.text} placeholder={t('files.search.placeholder')} aria-label={t('files.search.placeholder')} spellCheck={false} onChange={(e) => search.setText(e.target.value)} />
        </div>
        {running ? (
          <Button
            size="sm"
            type="button"
            onClick={(e) => {
              // React turns this very button into the submit button before the browser is done
              // with the click, which would then start the search again.
              e.preventDefault();
              stop();
            }}
          >
            {t('files.search.stop')}
          </Button>
        ) : (
          <Button size="sm" type="submit" disabled={!here || !search.text.trim()}>
            {t('files.search.go')}
          </Button>
        )}
        <IconButton size="sm" type="button" label={t('files.search.close')} onClick={onClose}>
          <Icon name="dismiss" size={13} />
        </IconButton>
      </form>
      <div className="fs-status">
        {running && (
          <span className="fs-line">
            <Spinner />
            {t('files.search.running', { count: s.folders })}
          </span>
        )}
        <div role="status">
          {!s && here && <p>{t('files.search.hint', { path: iso(here) })}</p>}
          {s?.end && <p>{s.hits.length ? t('files.search.found', { count: s.hits.length, path: iso(s.root) }) : s.end === 'complete' ? t('files.search.none', { query: s.query, path: iso(s.root) }) : null}</p>}
          {note && <p className="fs-note">{note}</p>}
          {s?.end && s.unreadable > 0 && <p className="fs-note">{t('files.search.unreadable', { count: s.unreadable })}</p>}
        </div>
      </div>
      <ul className="fs-list" ref={list} aria-label={t('files.search.results')}>
        {s?.hits.map((h, i) => (
          <li key={`${i}:${h.path}`}>
            <button type="button" className="ssh-frow fs-row" title={h.path} onClick={() => onGo(h)}>
              <FileIcon entry={h} />
              <span className="fs-name" dir="ltr">
                {h.name}
              </span>
              <span className="fs-in" dir="ltr">
                {parentOf(h)}
              </span>
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
