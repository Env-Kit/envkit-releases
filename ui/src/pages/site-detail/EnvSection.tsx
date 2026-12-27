import { lazy, Suspense, useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';

// Lazily loaded so CodeMirror (~800 KB) stays out of the SiteDetail chunk.
const DotenvEditor = lazy(() => import('@/components/editors/DotenvEditor'));
import { Badge, Button, Callout, Empty, Hint, Spinner } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { ActionBar } from '@/components/ui/ActionBar';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';
import { copyText } from '@/lib/clipboard';
import { errorMessage } from '@/lib/error-text';
import { useConfirm } from '@/lib/use-confirm';
import { useDirtyFlag } from '@/lib/dirty-guard';

/** `.env` file editor for a site — pick a file, edit, Copy / Revert / Save. */
export function EnvSection({ name }: { name: string }) {
  const { t } = useTranslation();
  const toast = useToast();
  const { runAction } = useAction();

  const [files, setFiles] = useState<string[]>([]);
  const [selected, setSelected] = useState('');
  const [original, setOriginal] = useState('');
  const [value, setValue] = useState('');
  const [loaded, setLoaded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);
  // Why the chosen file could not be read. While it is set there is no editor and no Save: an empty
  // editor over a file that exists would replace it on the next save.
  const [loadError, setLoadError] = useState<string | null>(null);
  // The file the editor holds (set when its read lands), so Save never writes one file's text into another.
  const [shownFile, setShownFile] = useState('');
  const loadSeq = useRef(0);
  const { confirm, dialog: confirmDialog } = useConfirm();
  const dirty = value !== original;
  useDirtyFlag(dirty && !loadError);

  // Load the file list once; default to .env when present.
  useEffect(() => {
    let alive = true;
    void (async () => {
      try {
        const list = await envkit.site.envList(name);
        if (!alive) return;
        setFiles(list);
        setSelected((cur) => cur || (list.includes('.env') ? '.env' : (list[0] ?? '')));
      } catch {
        if (alive) setFiles([]);
      } finally {
        if (alive) setLoaded(true);
      }
    })();
    return () => {
      alive = false;
    };
  }, [name]);

  const load = useCallback(
    async (file: string) => {
      if (!file) return;
      // A slow read of a file the user already left must not fill the editor.
      const seq = ++loadSeq.current;
      try {
        const content = await envkit.site.envRead(name, file);
        if (seq !== loadSeq.current) return;
        setOriginal(content);
        setValue(content);
        setShownFile(file);
        setLoadError(null);
      } catch (e) {
        if (seq !== loadSeq.current) return;
        setOriginal('');
        setValue('');
        setShownFile('');
        setLoadError(errorMessage(e));
      }
    },
    [name],
  );

  // Reload whenever the selected file changes.
  useEffect(() => {
    void load(selected);
  }, [selected, load]);

  // Picking another file drops this one's unsaved text: ask first.
  const pickFile = async (file: string) => {
    if (file === selected) return;
    if (dirty) {
      const ok = await confirm({
        title: t('common.discardChanges.title'),
        message: t('siteDetail.env.switchDiscard', { file: selected }),
        confirmLabel: t('common.discardChanges.discard'),
        variant: 'danger',
      });
      if (!ok) return;
    }
    setSelected(file);
  };

  const canSave = dirty && !loadError && shownFile === selected;

  const save = () =>
    runAction({
      key: `env-save-${name}`,
      label: t('siteDetail.env.save'),
      successToast: false,
      run: async () => {
        if (!canSave) return;
        setBusy(true);
        try {
          await envkit.site.envWrite(name, shownFile, value);
          setOriginal(value);
          toast.success(t('siteDetail.env.saved'));
        } finally {
          setBusy(false);
        }
      },
    });

  const revert = () => void load(selected);

  const copy = () => {
    void copyText(value).then((ok) => {
      if (!ok) return;
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1200);
    });
  };

  if (!loaded) {
    return (
      <div className="flex items-center gap-2 text-sm text-text-secondary">
        <Spinner /> {t('siteDetail.loading')}
      </div>
    );
  }

  if (files.length === 0) {
    return <Empty>{t('siteDetail.env.noFiles')}</Empty>;
  }

  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-center justify-between gap-3">
        <div className="flex shrink-0 items-center gap-2">
          <Dropdown
            controlSize="sm"
            value={selected}
            ariaLabel={t('siteDetail.env.fileLabel')}
            className="w-52"
            options={files.map((f) => ({ value: f, label: f }))}
            onChange={(v) => void pickFile(v)}
          />
          {dirty && !loadError && <Badge tone="warning">{t('siteDetail.env.dirtyHint')}</Badge>}
        </div>
        <ActionBar
          align="end"
          label={t('siteDetail.env.fileLabel')}
          items={[
            {
              id: 'copy',
              label: copied ? t('siteDetail.env.copied') : t('siteDetail.env.copy'),
              icon: copied ? 'check' : 'copy',
              disabled: !!loadError,
              onSelect: copy,
            },
            {
              id: 'revert',
              label: t('siteDetail.env.revert'),
              icon: 'clear',
              priority: 1,
              disabled: !dirty || busy,
              onSelect: revert,
            },
            {
              id: 'save',
              label: t('siteDetail.env.save'),
              icon: 'check',
              variant: 'primary',
              priority: 2,
              busy,
              disabled: !canSave,
              onSelect: () => void save(),
            },
          ]}
        />
      </div>

      {loadError ? (
        <Callout
          tone="danger"
          role="alert"
          title={t('siteDetail.env.loadFailed', { file: selected })}
          actions={
            <Button size="sm" variant="outline" onClick={() => void load(selected)}>
              {t('common.retry')}
            </Button>
          }
        >
          <pre className="whitespace-pre-wrap font-sans">{loadError}</pre>
        </Callout>
      ) : (
        <div className="min-h-[28rem] overflow-hidden rounded-md border border-input bg-background/60">
          <Suspense fallback={<div className="min-h-[28rem]" />}>
            <DotenvEditor
              value={value}
              onChange={setValue}
              onSave={() => {
                if (canSave && !busy) void save();
              }}
            />
          </Suspense>
        </div>
      )}

      <Hint>{t('siteDetail.env.saveHint')}</Hint>
      {confirmDialog}
    </div>
  );
}
