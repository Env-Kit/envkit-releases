import { useMemo } from 'react';
import { php } from '@codemirror/lang-php';
import { keymap } from '@codemirror/view';
import { Prec } from '@codemirror/state';
import { vscodeDark, vscodeLight } from '@uiw/codemirror-theme-vscode';
import { editorSearch } from '@/lib/editor-search';
import { useTheme } from '@/lib/theme';

/**
 * @param onRun  Invoked on Ctrl/Cmd+Enter so the REPL runs like a real console
 *               (Prec.highest so it wins over the editor's default Enter binding).
 */
export function useTinkerEditorSetup(onRun?: () => void) {
  const { theme } = useTheme();

  // plain: true — entire buffer is PHP; no <?php opening tag required (Tinker REPL style).
  const extensions = useMemo(
    () => [
      editorSearch,
      php({ plain: true }),
      Prec.highest(
        keymap.of([
          {
            key: 'Mod-Enter',
            run: () => {
              onRun?.();
              return true;
            },
          },
        ]),
      ),
    ],
    [onRun],
  );
  const editorTheme = theme === 'dark' ? vscodeDark : vscodeLight;

  return { extensions, editorTheme };
}

/**
 * Plain-text editor setup for the .env editor — no language plugin (dotenv has no
 * CodeMirror grammar in our deps), same VS Code theme as Tinker.
 *
 * @param onSave  Invoked on Ctrl/Cmd+S so the editor saves like a normal file
 *                (Prec.highest so it wins over the browser's default Save dialog).
 */
export function useDotenvEditorSetup(onSave?: () => void) {
  const { theme } = useTheme();

  const extensions = useMemo(
    () => [
      editorSearch,
      Prec.highest(
        keymap.of([
          {
            key: 'Mod-s',
            run: () => {
              onSave?.();
              return true;
            },
          },
        ]),
      ),
    ],
    [onSave],
  );
  const editorTheme = theme === 'dark' ? vscodeDark : vscodeLight;

  return { extensions, editorTheme };
}
