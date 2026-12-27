import { useEffect, useRef } from 'react';
import { useNavigate } from 'react-router-dom';
import { envkit } from '@/lib/envkit';
import { focusPageSearch, inEditor, openDialog, pastePlainText, routeAppShortcut, type AppShortcut } from '@/lib/app-shortcuts';

/**
 * The main window's app-wide shortcuts (lib/app-shortcuts.ts) and the macOS menu bar's page
 * commands (Edit → Find, Paste and Match Style; View → Refresh, Back, Forward).
 */
export function useAppShortcuts(refresh: () => Promise<void> | void): void {
  const navigate = useNavigate();
  const refreshRef = useRef(refresh);
  refreshRef.current = refresh;

  useEffect(() => {
    const mac = envkit.platform === 'darwin';
    const run = (action: AppShortcut): boolean => {
      switch (action) {
        case 'back':
          navigate(-1);
          return true;
        case 'forward':
          navigate(1);
          return true;
        case 'find':
          return focusPageSearch();
        case 'refresh':
          void refreshRef.current();
          return true;
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing) return;
      const action = routeAppShortcut(e, { mac, inEditor: inEditor(e.target), dialogOpen: !!openDialog() });
      if (!action) return;
      // Dev builds keep the webview reload on Cmd/Ctrl+R and F5.
      if (action === 'refresh' && (import.meta.env.DEV || e.repeat)) return;
      if (run(action)) e.preventDefault();
    };
    window.addEventListener('keydown', onKey);
    const offCommand = envkit.window.onCommand?.((cmd) => {
      if (cmd === 'pastePlain') void pastePlainText(() => envkit.shell.readClipboard?.() ?? Promise.resolve(''));
      else if (cmd === 'back' || cmd === 'forward' || cmd === 'find' || cmd === 'refresh') run(cmd);
    });
    return () => {
      window.removeEventListener('keydown', onKey);
      offCommand?.();
    };
  }, [navigate]);
}
