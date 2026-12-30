/**
 * A Files window (files.html): a Files tab dragged out of the strip, or moved by its menu, on its
 * own. The shell opens it (desktop files_win.rs) with `label`, `theme` and the first `tab` in
 * the query. Connections and the transfer queue live in envkitd, so nothing reconnects and the
 * transfers keep running; tabs dropped on this window arrive through files.tabArrived.
 */
import { StrictMode, useEffect } from 'react';
import { createRoot } from 'react-dom/client';
import { MemoryRouter } from 'react-router-dom';
import './globals.css';
import './styles/ssh.css';
import './styles/files.css';
import { AppContextMenu } from '@/components/ui/ContextMenu';
import { ErrorBoundary } from '@/components/ErrorBoundary';
import { installGlobalErrorReporting } from '@/lib/error-reporting';
import { applyLanguageAttrs, getInitialLanguage, loadWindowLanguage } from '@/lib/i18n';
import { useDocumentHiddenClass } from '@/lib/motion';
import { loadSupporter } from '@/lib/supporter';
import { applyThemeClass, getInitialTheme, subscribeResolvedTheme, type Theme } from '@/lib/theme';
import { ToastProvider } from '@/lib/toast';
import { envkit } from '@/lib/envkit';
import { FilesPage } from '@/pages/files/FilesPage';
import { receiveTab, tabFromQuery } from '@/pages/files/files-tabs';

installGlobalErrorReporting();

// Files dropped outside a drop target must not navigate the window away (as in main.tsx).
const preventFileDrop = (e: DragEvent) => e.preventDefault();
window.addEventListener('dragover', preventFileDrop, false);
window.addEventListener('drop', preventFileDrop, false);

const params = new URLSearchParams(window.location.search);
function initialTheme(): Theme {
  const q = params.get('theme');
  return q === 'light' || q === 'dark' ? q : getInitialTheme();
}
applyThemeClass(initialTheme());
applyLanguageAttrs(getInitialLanguage());
await loadWindowLanguage(getInitialLanguage());
applyLanguageAttrs(getInitialLanguage());

// The tab this window was opened for (with what it showed: lib/tab-carry.ts, in the first
// script), then the ones that arrive from other windows.
const first = tabFromQuery(window.location.search);
if (first) receiveTab(first, true);
envkit.files?.window?.onTabArrived((tab) => receiveTab(tab));

function FilesWindow() {
  // Animations pause while this window is hidden.
  useDocumentHiddenClass();
  // Theme changes made in another window, and the supporter theme, as the Servers window does.
  useEffect(() => subscribeResolvedTheme(applyThemeClass), []);
  useEffect(() => {
    (envkit.config() as Promise<{ general?: Record<string, unknown> } | null>)
      .then((c) => loadSupporter(c?.general ?? null))
      .catch(() => {});
  }, []);
  return (
    <div className={envkit.platform === 'darwin' ? 'files-window mac' : 'files-window'}>
      <FilesPage mode="window" />
    </div>
  );
}

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <ErrorBoundary>
      <ToastProvider>
        <MemoryRouter>
          <FilesWindow />
        </MemoryRouter>
        <AppContextMenu />
      </ToastProvider>
    </ErrorBoundary>
  </StrictMode>,
);
