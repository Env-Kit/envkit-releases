/**
 * A torn-off Servers window (ssh.html): the SSH section on its own, without
 * the sidebar or the Sessions home. The shell opens it (desktop ssh.rs) with `label` and `theme`
 * in the query; the tabs it shows come from envkitd's layout doc, so nothing reconnects.
 */
import { StrictMode, useEffect } from 'react';
import { createRoot } from 'react-dom/client';
import { MemoryRouter } from 'react-router-dom';
import './globals.css';
import './styles/ssh.css';
import './styles/files.css';
import '@xterm/xterm/css/xterm.css';
import { AppContextMenu } from '@/components/ui/ContextMenu';
import { ErrorBoundary } from '@/components/ErrorBoundary';
import { installGlobalErrorReporting } from '@/lib/error-reporting';
import { applyLanguageAttrs, getInitialLanguage, loadWindowLanguage } from '@/lib/i18n';
import { useDocumentHiddenClass } from '@/lib/motion';
import { loadSupporter } from '@/lib/supporter';
import { applyThemeClass, getInitialTheme, subscribeResolvedTheme, type Theme } from '@/lib/theme';
import { ToastProvider } from '@/lib/toast';
import { envkit } from '@/lib/envkit';
import { SshSection } from '@/pages/ssh/SshSection';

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

function SshWindow() {
  // Animations pause while this window is hidden.
  useDocumentHiddenClass();
  // Theme changes made in another window, and the supporter theme, as the log window does.
  useEffect(() => subscribeResolvedTheme(applyThemeClass), []);
  useEffect(() => {
    (envkit.config() as Promise<{ general?: Record<string, unknown> } | null>)
      .then((c) => loadSupporter(c?.general ?? null))
      .catch(() => {});
  }, []);
  return (
    <div className="ssh-window">
      <SshSection mode="window" />
    </div>
  );
}

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <ErrorBoundary>
      <ToastProvider>
        <MemoryRouter>
          <SshWindow />
        </MemoryRouter>
        <AppContextMenu />
      </ToastProvider>
    </ErrorBoundary>
  </StrictMode>,
);
