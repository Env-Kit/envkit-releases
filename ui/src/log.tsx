import { prettifyError } from '@/lib/pretty-error';
import { StrictMode, useCallback, useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { AppContextMenu } from '@/components/ui/ContextMenu';
import { useTranslation } from 'react-i18next';
import './globals.css';
import { LogEntryTable } from '@/components/logs/LogEntryTable';
import { Button } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { cn } from '@/lib/utils';
import { getInitialLanguage, applyLanguageAttrs, loadWindowLanguage } from '@/lib/i18n';
import { ToastProvider } from '@/lib/toast';
import { getInitialTheme, applyThemeClass, subscribeResolvedTheme, type Theme } from '@/lib/theme';
import { loadSupporter } from '@/lib/supporter';

/** Room the macOS traffic lights take on the physical left (same inset as the main window). */
const MAC_LIGHTS_PX = 78;

const params = new URLSearchParams(window.location.search);

/** Theme passed by the opener (matches the main window), falling back to the
 *  persisted value — applied before first paint to avoid a wrong-colour flash. */
function initialLogTheme(): Theme {
  const q = params.get('theme');
  return q === 'light' || q === 'dark' ? q : getInitialTheme();
}
applyThemeClass(initialLogTheme());

function LogWindow() {
  const { t, i18n } = useTranslation();
  const logId = params.get('id');
  const label = params.get('label') || 'Log';
  const [notice, setNotice] = useState('');
  const [clearing, setClearing] = useState(false);
  const [reloadKey, setReloadKey] = useState(0);

  useEffect(() => {
    document.title = label;
  }, [label]);

  // Follow theme changes made in other windows (the preference persists to
  // localStorage, which fires a 'storage' event across the shared file://
  // origin) and the OS appearance while the preference is "system".
  useEffect(() => subscribeResolvedTheme(applyThemeClass), []);

  // The log window is its own page: paint the supporter theme (Gold, Midnight…) like the main
  // window and the tray popover do, or it stayed on the default colours. Importing supporter.ts
  // already paints the cached theme before first render; this re-decides from the config.
  useEffect(() => {
    (envkit.config() as Promise<{ general?: Record<string, unknown> } | null>)
      .then((c) => loadSupporter(c?.general ?? null))
      .catch(() => {});
  }, []);

  // Empty the file so only what happens NEXT is on screen (envkit-releases #124).
  // The table re-reads; the engine resets the follow offset, so the live tail
  // keeps working after it. Clearing does not emit a truncation the viewer
  // would reload on by itself — the offset is already zero.
  const clear = useCallback(async () => {
    if (!logId || clearing) return;
    setClearing(true);
    try {
      await envkit.logs.clear(logId);
      setReloadKey((n) => n + 1);
      setNotice(t('logs.cleared'));
    } catch (err) {
      // Windows keeps a running service's log locked; the engine explains that.
      setNotice(prettifyError(err));
    } finally {
      setClearing(false);
    }
  }, [clearing, logId, t]);

  // Let the notice fade on its own — this window has no toast host for it.
  useEffect(() => {
    if (!notice) return;
    const id = window.setTimeout(() => setNotice(''), 4000);
    return () => window.clearTimeout(id);
  }, [notice]);

  // macOS: the window has no native title bar (hiddenInset / Overlay, as the main window), so
  // this header IS the title bar: the label shows once, the traffic lights sit in the first
  // 78 px and the empty part moves the window. Windows/Linux keep the native frame, which
  // already shows the label, so the header carries only the notice and Clear log.
  const isMac = envkit.platform === 'darwin';

  return (
    <div className="flex h-screen min-h-0 flex-col bg-background">
      <header
        dir="ltr"
        className={cn(
          'flex shrink-0 items-center border-b border-border',
          isMac ? 'app-drag h-[var(--titlebar-h)] pe-2' : 'px-4 py-2',
        )}
        style={isMac ? { paddingLeft: MAC_LIGHTS_PX } : undefined}
      >
        <div dir={i18n.dir()} className="flex min-w-0 flex-1 items-center gap-3">
          <h1 className={isMac ? 'truncate text-[13px] font-semibold text-foreground' : 'sr-only'}>{label}</h1>
          {notice && (
            <span className="truncate text-xs text-text-secondary" role="status">
              {notice}
            </span>
          )}
          <Button
            size="sm"
            className="app-no-drag ms-auto"
            onClick={() => void clear()}
            disabled={!logId}
            busy={clearing}
          >
            {t('logs.clear')}
          </Button>
        </div>
      </header>
      {logId ? (
        <LogEntryTable sourceId={logId} label={label} heightClass="min-h-0 flex-1" reloadKey={reloadKey} />
      ) : (
        <p className="p-4 text-sm text-text-muted">{t('logs.empty')}</p>
      )}
    </div>
  );
}

// i18n is initialized on import of '@/lib/i18n' (with the persisted language);
// set the document direction (RTL for Arabic) before first paint, and load the
// (code-split) non-English bundle before render so there's no English flash.
// A community language (e.g. ru) comes from the user's locale files, not a bundle (#258).
applyLanguageAttrs(getInitialLanguage());
await loadWindowLanguage(getInitialLanguage());
applyLanguageAttrs(getInitialLanguage());

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <ToastProvider>
      <LogWindow />
      <AppContextMenu />
    </ToastProvider>
  </StrictMode>,
);
