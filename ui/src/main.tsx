// First: it must look at localStorage before any other module writes to it.
import '@/lib/fresh-install';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { AppContextMenu } from '@/components/ui/ContextMenu';
import { MotionConfig } from 'motion/react';
import type { ReactNode } from 'react';
import './globals.css';
// The SSH section's styles load with the app, not with its lazy chunk: in the packaged Tauri
// window the chunk's stylesheet never attached on macOS (Servers unstyled).
import './styles/ssh.css';
import './styles/files.css';
import '@xterm/xterm/css/xterm.css';
import { App } from '@/App';
import { ErrorBoundary } from '@/components/ErrorBoundary';
import { installGlobalErrorReporting } from '@/lib/error-reporting';
import { ToastProvider } from '@/lib/toast';
import { ActionProvider } from '@/lib/action';
import { StoreProvider } from '@/lib/store';
import { ThemeProvider, applyThemePreference, getInitialPreference } from '@/lib/theme';
import { syncVibrancyClass } from '@/lib/window-material';
import { installWindowHiddenBridge } from '@/lib/window-hidden';
import { envkit } from '@/lib/envkit';
import { isReopen } from '@/lib/boot-snapshot';
import { loadRoute } from '@/lib/prefetch-routes';
import { usePrefersReducedMotion } from '@/lib/use-prefers-reduced-motion';
import i18n, {
  LanguageProvider,
  applyLanguageAttrs,
  ensureLanguage,
  getInitialLanguage,
} from '@/lib/i18n';
import { installTrayLabels } from '@/lib/tray-labels';
import { installTruncatedTitles } from '@/lib/truncated-title';

// Capture uncaught errors / rejected promises / console.error into app.log as
// early as possible, before any app code runs.
performance.mark('ek:main');
installGlobalErrorReporting();

// Defense-in-depth: swallow any file dropped onto the window outside a drop
// target that handles it (the Databases import dialog's own onDrop runs first,
// on the React root). Without this the browser would navigate to
// file:///…/dropped-file and replace the whole app (the main process also blocks
// such navigations, but this stops the attempt from ever starting).
const preventFileDrop = (e: DragEvent) => {
  e.preventDefault();
};
window.addEventListener('dragover', preventFileDrop, false);
window.addEventListener('drop', preventFileDrop, false);

// Likewise nothing is meant to be dragged OUT: links and images are natively
// draggable, so a click-and-drag on a site card's title pulled out a
// "file:///…/index.html#/sites/<name>" ghost. Elements that opt in with
// draggable="true" keep working.
window.addEventListener(
  'dragstart',
  (e) => {
    const el = e.target instanceof Element ? e.target : null;
    if (!el?.closest('[draggable="true"]')) e.preventDefault();
  },
  true,
);

// Cut-off text ("…") shows its full text on hover (#223: longer translations).
installTruncatedTitles();

// Windows glass window runs unthrottled: take document.hidden from main instead.
installWindowHiddenBridge(envkit.window.onHidden);

// Apply the persisted theme + language before first paint to avoid a flash.
// (applyThemePreference also tells main, so the macOS vibrant material matches
// and a "system" preference follows the OS appearance.)
applyThemePreference(getInitialPreference());
applyLanguageAttrs(getInitialLanguage());
// macOS vibrant window: mirror main's decision as html.vibrancy BEFORE the first
// render, or the shell would paint opaque for a frame and then go to glass.
await syncVibrancyClass();
performance.mark('ek:vibrancy');

// Non-English bundles are code-split — load the persisted one BEFORE first
// render so ar/de/fa/es users never see an English flash. Local dynamic import,
// so the await is a few ms; a failure just renders the English fallback.
await ensureLanguage(getInitialLanguage());
performance.mark('ek:language');
// The native tray menu follows the app's language (the Tauri shell; a no-op in Electron).
installTrayLabels(i18n, (labels) => envkit.tray.setLabels(labels));

// A window rebuilt after an unload (boot-snapshot.ts) loads its route's page chunk before the first
// render, so the page renders at once instead of suspending while the window appears (capped).
if (isReopen()) {
  const route = window.location.hash.replace(/^#/, '') || '/';
  await Promise.race([loadRoute(route).catch(() => undefined), new Promise((r) => window.setTimeout(r, 300))]);
  performance.mark('ek:route');
}

/** The OS setting, or Settings → Performance → Reduce visual effects ('always'). */
function AppMotion({ children }: { children: ReactNode }) {
  return <MotionConfig reducedMotion={usePrefersReducedMotion() ? 'always' : 'user'}>{children}</MotionConfig>;
}

performance.mark('ek:render');
createRoot(document.getElementById('root')!).render(
  <StrictMode>
    {/* reducedMotion="user" → every motion/react animation (toasts, update notice,
        Discord banner, progress bars) honors the OS "reduce motion" setting:
        transform/layout animation is dropped, opacity crossfades remain. WCAG 2.3.3. */}
    <AppMotion>
      <ErrorBoundary>
        <ThemeProvider>
          <LanguageProvider>
            <ToastProvider>
              <ActionProvider>
                <StoreProvider>
                  <App />
                  <AppContextMenu />
                </StoreProvider>
              </ActionProvider>
            </ToastProvider>
          </LanguageProvider>
        </ThemeProvider>
      </ErrorBoundary>
    </AppMotion>
  </StrictMode>,
);

// React has mounted (the SplashScreen now covers the window) — remove the static
// HTML boot loader so the two don't stack.
document.getElementById('boot-loader')?.remove();
