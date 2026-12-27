import { useMemo } from 'react';
import CodeMirror from '@uiw/react-codemirror';
import { json } from '@codemirror/lang-json';
import { keymap } from '@codemirror/view';
import { Prec } from '@codemirror/state';
import { vscodeDark, vscodeLight } from '@uiw/codemirror-theme-vscode';
import { editorSearch } from '@/lib/editor-search';
import { useTheme } from '@/lib/theme';

/**
 * JSON (MongoDB Extended JSON) editor for the Databases page's document
 * editing. Lazily loaded like DotenvEditor so CodeMirror stays out of the
 * Databases route chunk. Ctrl/Cmd+S saves.
 */
export default function JsonEditor({
  value,
  onChange,
  onSave,
  label,
}: {
  value: string;
  onChange: (v: string) => void;
  onSave?: () => void;
  /** Accessible name of the editing area. */
  label: string;
}) {
  const { theme } = useTheme();
  const extensions = useMemo(
    () => [
      editorSearch,
      json(),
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
  return (
    <div dir="ltr" className="overflow-hidden rounded-lg border border-border">
      <CodeMirror
        value={value}
        minHeight="14rem"
        maxHeight="50vh"
        extensions={extensions}
        theme={theme === 'dark' ? vscodeDark : vscodeLight}
        onChange={onChange}
        aria-label={label}
        basicSetup={{ lineNumbers: true, foldGutter: true, highlightActiveLine: true, autocompletion: false }}
        className="text-xs [&_.cm-editor]:outline-none [&_.cm-scroller]:font-mono"
      />
    </div>
  );
}
