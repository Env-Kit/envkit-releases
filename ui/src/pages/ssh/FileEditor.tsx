/**
 * Servers → SSH: a remote file opened from the SFTP panel, over the terminal of its tab.
 * CodeMirror with the file's language, line numbers, search (Ctrl+F) and Ctrl+S to save over
 * SFTP (sftp.write: a temp file renamed over it, permissions kept). A file changed on the server
 * since it was opened is never overwritten without asking. Every other kind of file opens in its
 * viewer (FileViewer: images with zoom, video, audio, PDF, fonts, archives, hex for a binary);
 * Markdown, JSON and CSV/TSV show a preview with the source a click away. A file over 5 MB is
 * offered as a download. Lazily loaded with CodeMirror.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import CodeMirror, { type ReactCodeMirrorRef } from '@uiw/react-codemirror';
import { EditorView, keymap } from '@codemirror/view';
import { EditorState, Prec, type Extension } from '@codemirror/state';
import { openSearchPanel } from '@codemirror/search';
import { vscodeDark, vscodeLight } from '@uiw/codemirror-theme-vscode';
import type { SftpFile, SftpStat } from '@shared/ssh';
import { Icon } from '@/components/Icon';
import { shortcutLabel } from '@/lib/app-shortcuts';
import { Button, IconButton, Spinner } from '@/components/ui/primitives';
import { editorSearch } from '@/lib/editor-search';
import { envkit } from '@/lib/envkit';
import { editorLang, type EditorLang } from '@/lib/file-icons';
import { hasPreview, isByteViewer, viewerKind } from '@/lib/file-viewer';
import { formatSize, permString } from '@/lib/ssh';
import { useTheme } from '@/lib/theme';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import { useDirtyFlag } from '@/lib/dirty-guard';
import { setUnsavedFile } from '@/lib/ssh-unsaved';
import { FileIcon } from './FileIcon';
import { ArchiveView, ByteViewer, CsvPreview, HexView, JsonTree, MarkdownPreview } from './FileViewer';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));
const errCode = (e: unknown) => (e && typeof e === 'object' && 'code' in e ? String((e as { code?: unknown }).code ?? '') : '');

/** The language's CodeMirror support, loaded only when a file of it opens. */
async function languageFor(lang: EditorLang): Promise<Extension | null> {
  const stream = async (load: () => Promise<Parameters<typeof import('@codemirror/language').StreamLanguage.define>[0]>) => {
    const [{ StreamLanguage }, mode] = await Promise.all([import('@codemirror/language'), load()]);
    return StreamLanguage.define(mode);
  };
  switch (lang) {
    case 'php':
      return (await import('@codemirror/lang-php')).php();
    case 'javascript':
    case 'typescript':
    case 'jsx':
    case 'tsx': {
      const { javascript } = await import('@codemirror/lang-javascript');
      return javascript({ typescript: lang === 'typescript' || lang === 'tsx', jsx: lang === 'jsx' || lang === 'tsx' });
    }
    case 'json':
      return (await import('@codemirror/lang-json')).json();
    case 'html':
      return (await import('@codemirror/lang-html')).html();
    case 'css':
      return (await import('@codemirror/lang-css')).css();
    case 'python':
      return stream(async () => (await import('@codemirror/legacy-modes/mode/python')).python);
    case 'yaml':
      return stream(async () => (await import('@codemirror/legacy-modes/mode/yaml')).yaml);
    case 'xml':
      return stream(async () => (await import('@codemirror/legacy-modes/mode/xml')).xml);
    case 'sql':
      return stream(async () => (await import('@codemirror/legacy-modes/mode/sql')).mySQL);
    case 'shell':
      return stream(async () => (await import('@codemirror/legacy-modes/mode/shell')).shell);
    case 'nginx':
      return stream(async () => (await import('@codemirror/legacy-modes/mode/nginx')).nginx);
    case 'ini':
    case 'dotenv':
      return stream(async () => (await import('@codemirror/legacy-modes/mode/properties')).properties);
    case 'dockerfile':
      return stream(async () => (await import('@codemirror/legacy-modes/mode/dockerfile')).dockerFile);
    case 'rust':
      return stream(async () => (await import('@codemirror/legacy-modes/mode/rust')).rust);
    case 'go':
      return stream(async () => (await import('@codemirror/legacy-modes/mode/go')).go);
    case 'java':
      return stream(async () => (await import('@codemirror/legacy-modes/mode/clike')).java);
    case 'cpp':
      return stream(async () => (await import('@codemirror/legacy-modes/mode/clike')).cpp);
    default:
      return null;
  }
}

type Ask = null | 'conflict' | 'discard' | 'reload';

/**
 * Unsaved edits survive the editor going away (another tab in front, a dropped connection):
 * the text and the file as it was read come back when the same file opens again in that tab.
 */
const drafts = new Map<string, { file: SftpFile; text: string; readOnly: boolean }>();

export interface FileEditorProps {
  tab: string;
  path: string;
  /** Opened with Edit (writable at once) rather than Open (read-only until switched). */
  edit: boolean;
  onClose: () => void;
  onDownload: () => void;
  /** Saved (or an archive extracted): the listing refreshes. */
  onSaved: () => void;
  /** The editor's dirty state, for the tab strip and "close with unsaved changes". */
  onDirty?: (dirty: boolean) => void;
}

const isMac = envkit.platform === 'darwin';

export default function FileEditor({ tab, path, edit, onClose, onDownload, onSaved, onDirty }: FileEditorProps) {
  const { t } = useTranslation();
  const toast = useToast();
  const { theme } = useTheme();
  const name = path.slice(path.lastIndexOf('/') + 1) || path;
  const vk = viewerKind(name);
  // Media, PDF, fonts and archives open in their viewer (no text read).
  const byteKind = isByteViewer(vk) ? (vk as 'image' | 'video' | 'audio' | 'pdf' | 'font') : null;
  const viewerOnly = byteKind !== null || vk === 'archive';
  const [stat, setStat] = useState<SftpStat | null>(null);
  const [viewKey, setViewKey] = useState(0);
  const draftKey = `${tab}\u0000${path}`;
  const [draft] = useState(() => drafts.get(draftKey) ?? null);
  const [file, setFile] = useState<SftpFile | null>(draft?.file ?? null);
  const [error, setError] = useState<string | null>(null);
  const [text, setText] = useState(draft?.text ?? '');
  const [original, setOriginal] = useState(draft?.file.text ?? '');
  const [readOnly, setReadOnly] = useState(draft ? draft.readOnly : !edit);
  // Markdown / JSON / CSV: the preview when opened to look at, the source when opened to edit.
  const [preview, setPreview] = useState(hasPreview(vk) && !edit && !draft);
  const [saving, setSaving] = useState(false);
  const [ask, setAsk] = useState<Ask>(null);
  const [lang, setLang] = useState<Extension | null>(null);
  const cm = useRef<ReactCodeMirrorRef>(null);
  const dirty = file?.text !== undefined && text !== original;

  const load = useCallback(async () => {
    const api = envkit.ssh;
    if (!api) return;
    setError(null);
    setFile(null);
    try {
      const f = await api.sftp.read(tab, path, false);
      setFile(f);
      if (typeof f.text === 'string') {
        setText(f.text);
        setOriginal(f.text);
      }
    } catch (e) {
      setError(errText(e));
    }
  }, [tab, path]);
  useEffect(() => {
    if (!draft && !viewerOnly) void load();
  }, [load, draft, viewerOnly]);

  // Keep the unsaved text for when this file opens again (cleared on save, discard or a clean close).
  const live = useRef({ file, text, readOnly, dirty: false });
  live.current = { file, text, readOnly, dirty: file?.text !== undefined && text !== original };
  useEffect(
    () => () => {
      const l = live.current;
      if (l.dirty && l.file) drafts.set(draftKey, { file: l.file, text: l.text, readOnly: l.readOnly });
      else drafts.delete(draftKey);
      setUnsavedFile(tab, path, !!(l.dirty && l.file));
    },
    [draftKey],
  );
  useEffect(() => {
    if (edit) {
      setReadOnly(false);
      setPreview(false);
    }
  }, [edit]);

  useEffect(() => {
    let live = true;
    void languageFor(editorLang(name)).then((l) => live && setLang(l), () => {});
    return () => {
      live = false;
    };
  }, [name]);

  useEffect(() => onDirty?.(dirty), [dirty, onDirty]);
  // A tab with unsaved changes stays in this window (lib/ssh-unsaved.ts).
  useEffect(() => setUnsavedFile(tab, path, dirty), [dirty, tab, path]);
  // Another page asks first; "Discard" there drops the kept draft too.
  useDirtyFlag(dirty, () => {
    live.current.dirty = false;
  });

  const save = useCallback(
    async (force = false) => {
      const api = envkit.ssh;
      if (!api || !file || readOnly || saving) return;
      if (!dirty && !force) return;
      setSaving(true);
      const body = text;
      try {
        const st = await api.sftp.write(tab, path, body, { mtime: file.mtime, size: file.size, force });
        setFile({ ...file, ...st, text: body });
        setOriginal(body);
        setAsk(null);
        toast.success(t('ssh.editor.saved', { name }));
        onSaved();
      } catch (e) {
        if (errCode(e) === 'CONFLICT') setAsk('conflict');
        else toast.error(errText(e), { reported: false });
      } finally {
        setSaving(false);
      }
    },
    [file, readOnly, saving, dirty, text, tab, path, toast, t, name, onSaved],
  );

  const tryClose = () => (dirty ? setAsk('discard') : onClose());

  const saveRef = useRef(save);
  saveRef.current = save;
  const extensions = useMemo(() => {
    const ex: Extension[] = [
      editorSearch,
      EditorView.lineWrapping,
      Prec.highest(
        keymap.of([
          {
            key: 'Mod-s',
            preventDefault: true,
            run: () => {
              void saveRef.current();
              return true;
            },
          },
        ]),
      ),
    ];
    if (lang) ex.push(lang);
    if (readOnly) ex.push(EditorState.readOnly.of(true));
    return ex;
  }, [lang, readOnly]);

  const kind = file?.tooLarge ? 'large' : file?.binary ? 'binary' : file && typeof file.text === 'string' ? 'text' : null;
  const shownStat: SftpStat | null = file ?? stat;
  const canHex = !!envkit.ssh?.sftp.readRange && envkit.ssh.sftp.caps?.().readRange !== false;
  const formatJson = () => {
    try {
      setText(`${JSON.stringify(JSON.parse(text), null, 2)}\n`);
    } catch {
      toast.error(t('ssh.viewer.invalidJsonShort'), { reported: false });
    }
  };

  return (
    <section
      className="ssh-editor"
      aria-label={t('ssh.editor.label', { name })}
      onKeyDown={(e) => {
        if (e.key === 'Escape' && !e.defaultPrevented && !(e.target as HTMLElement).closest('.cm-panels')) {
          e.preventDefault();
          if (ask) setAsk(null);
          else tryClose();
        }
        if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
          e.preventDefault();
          void save();
        }
      }}
    >
      <header className="ssh-ed-head">
        <FileIcon entry={{ name, kind: 'file' }} size={18} />
        {/* The title block takes the leftover width and truncates; every control keeps its size
            (a narrow editor wrapped "Read-only" onto two lines, Mac test 2026-11-26). */}
        <div className="ssh-ed-title min-w-0 flex-1">
          <div className="flex min-w-0 items-center gap-2">
            <span className="ssh-trunc ssh-ltr text-sm font-semibold">{name}</span>
            {dirty && <span className="ssh-ed-dirty" role="img" aria-label={t('ssh.editor.unsaved')} title={t('ssh.editor.unsaved')} />}
          </div>
          <div className="ssh-trunc ssh-ltr ssh-mono text-2xs text-text-muted" title={path}>
            {path}
            {shownStat ? ` · ${formatSize(shownStat.size)}${shownStat.perm != null ? ` · ${permString(shownStat.perm)}` : ''}` : ''}
          </div>
        </div>
        {kind === 'text' && hasPreview(vk) && (
          <div className="ssh-seg shrink-0" role="group" aria-label={t('ssh.viewer.mode')}>
            <button type="button" aria-pressed={preview} className={cn(preview && 'on')} onClick={() => setPreview(true)}>
              <Icon name={vk === 'json' ? 'layers' : 'eye'} size={13} />
              {vk === 'json' ? t('ssh.viewer.tree') : vk === 'csv' ? t('ssh.viewer.table') : t('ssh.viewer.preview')}
            </button>
            <button type="button" aria-pressed={!preview} className={cn(!preview && 'on')} onClick={() => setPreview(false)}>
              <Icon name="fileCode" size={13} />
              {t('ssh.viewer.source')}
            </button>
          </div>
        )}
        {kind === 'text' && vk === 'json' && !preview && !readOnly && (
          <Button size="sm" variant="ghost" className="shrink-0" onClick={formatJson}>
            {t('ssh.viewer.format')}
          </Button>
        )}
        {kind === 'text' && (
          <>
            <button
              type="button"
              className={cn('ssh-follow shrink-0 whitespace-nowrap', !readOnly && 'on')}
              aria-pressed={!readOnly}
              onClick={() => {
                if (readOnly) setPreview(false);
                setReadOnly((v) => !v);
              }} title={readOnly ? t('ssh.editor.readOnlyHint') : t('ssh.editor.editingHint')}>
              <Icon name={readOnly ? 'lock' : 'edit'} size={13} />
              {readOnly ? t('ssh.editor.readOnly') : t('ssh.editor.editing')}
            </button>
            <IconButton size="sm" label={t('ssh.editor.search')} title={`${t('ssh.editor.search')} (${shortcutLabel('F', isMac)})`} disabled={preview} onClick={() => cm.current?.view && openSearchPanel(cm.current.view)}>
              <Icon name="search" size={15} />
            </IconButton>
          </>
        )}
        <IconButton size="sm" label={t('ssh.download')} onClick={onDownload}>
          <Icon name="download" size={15} />
        </IconButton>
        <IconButton size="sm" label={t('ssh.editor.reload')} onClick={() => (viewerOnly ? setViewKey((k) => k + 1) : dirty ? setAsk('reload') : void load())} disabled={!viewerOnly && !file && !error}>
          <Icon name="refresh" size={15} />
        </IconButton>
        {kind === 'text' && (
          <Button size="sm" variant={dirty && !readOnly ? 'primary' : 'ghost'} disabled={readOnly || !dirty} busy={saving} onClick={() => void save()} title={shortcutLabel('S', isMac)}>
            <Icon name="save" size={14} />
            {t('ssh.editor.save')}
          </Button>
        )}
        <IconButton size="sm" label={t('ssh.editor.close')} onClick={tryClose}>
          <Icon name="dismiss" size={15} />
        </IconButton>
      </header>
      <div className="ssh-ed-body">
        {byteKind ? (
          <ByteViewer key={viewKey} tab={tab} path={path} name={name} kind={byteKind} onDownload={onDownload} onStat={setStat} />
        ) : vk === 'archive' ? (
          <ArchiveView key={viewKey} tab={tab} path={path} name={name} onDownload={onDownload} onChanged={onSaved} />
        ) : error ? (
          <div className="ssh-ed-msg">
            <p className="text-danger">{error}</p>
            <Button size="sm" onClick={() => void load()}>
              {t('common.retry')}
            </Button>
          </div>
        ) : !file ? (
          <div className="ssh-ed-msg">
            <Spinner label={t('ssh.editor.opening')} />
          </div>
        ) : kind === 'text' && preview ? (
          <div className="ssh-ed-preview">{vk === 'markdown' ? <MarkdownPreview text={text} /> : vk === 'json' ? <JsonTree text={text} /> : <CsvPreview name={name} text={text} />}</div>
        ) : kind === 'text' ? (
          <div dir="ltr" className="ssh-ed-cm">
            <CodeMirror
              ref={cm}
              value={text}
              height="100%"
              autoFocus
              extensions={extensions}
              theme={theme === 'dark' ? vscodeDark : vscodeLight}
              onChange={setText}
              aria-label={t('ssh.editor.label', { name })}
              basicSetup={{ lineNumbers: true, foldGutter: true, highlightActiveLine: !readOnly, autocompletion: false, searchKeymap: true }}
            />
          </div>
        ) : kind === 'binary' && canHex ? (
          <HexView tab={tab} path={path} onDownload={onDownload} />
        ) : (
          <div className="ssh-ed-msg">
            <span className="ssh-empty-ic" aria-hidden>
              <Icon name="file" size={22} />
            </span>
            <p>{kind === 'large' ? t('ssh.editor.tooLarge', { size: formatSize(file.size) }) : t('ssh.editor.binary')}</p>
            <Button variant="primary" size="sm" onClick={onDownload}>
              <Icon name="download" size={14} />
              {t('ssh.download')}
            </Button>
          </div>
        )}
      </div>
      {ask && (
        <div className="ssh-overlay" role="alertdialog" aria-modal="true" aria-labelledby={`ed-ask-${tab}`}>
          <div className={cn('ssh-card', ask === 'conflict' && 'danger')}>
            <div className="ssh-card-head">
              <span className="ssh-card-ic" aria-hidden>
                <Icon name={ask === 'conflict' ? 'levelWarning' : 'save'} size={18} />
              </span>
              <h3 id={`ed-ask-${tab}`}>{ask === 'conflict' ? t('ssh.editor.conflictTitle') : t('ssh.editor.discardTitle')}</h3>
            </div>
            <p>{ask === 'conflict' ? t('ssh.editor.conflictBody', { name }) : t('ssh.editor.discardBody', { name })}</p>
            <div className="flex flex-wrap justify-end gap-2">
              <Button autoFocus onClick={() => setAsk(null)}>
                {t('ssh.cancel')}
              </Button>
              {ask === 'conflict' ? (
                <>
                  <Button
                    onClick={() => {
                      setAsk(null);
                      void load();
                    }}
                  >
                    {t('ssh.editor.loadTheirs')}
                  </Button>
                  <Button variant="danger" busy={saving} onClick={() => void save(true)}>
                    {t('ssh.editor.overwrite')}
                  </Button>
                </>
              ) : (
                <Button
                  variant="danger"
                  onClick={() => {
                    const then = ask;
                    live.current.dirty = false;
                    setAsk(null);
                    setText(original);
                    if (then === 'reload') void load();
                    else onClose();
                  }}
                >
                  {t('ssh.editor.discard')}
                </Button>
              )}
            </div>
          </div>
        </div>
      )}
    </section>
  );
}
